//! The OpenGL renderer of the map.
//!
//! Everything is drawn from longitude and latitude, and projected in the vertex shaders, so that
//! moving the camera only changes uniforms.

use super::camera::{Camera, unit};
use super::scene::{Scene, arc};
use anyhow::{Context as _, anyhow};
use glow::HasContext;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

/// Shared by all vertex shaders. Must match `Camera::project`.
const COMMON: &str = r"
const float PI = 3.14159265358979;
uniform vec2 u_center;   // longitude and latitude
uniform float u_scale;   // pixels per radian
uniform float u_morph;   // 0: flat map, 1: globe
uniform vec2 u_viewport; // pixels
uniform float u_copy;    // horizontal repetition of the flat map

float wrap_pi(float a) { return a - 2.0 * PI * floor((a + PI) / (2.0 * PI)); }

float miller(float lat) {
    return 1.25 * log(tan(PI / 4.0 + 0.4 * clamp(lat, -PI / 2.0, PI / 2.0)));
}

// Returns the position in pixels, and the visibility: negative on the far side of the globe.
vec3 project(float rel, float lat, float alt) {
    vec2 flat_pos = vec2(rel + u_copy * 2.0 * PI, miller(lat) - miller(u_center.y) + alt * 0.45);
    vec3 p = (1.0 + alt) * vec3(cos(lat) * sin(rel), sin(lat), cos(lat) * cos(rel));
    float c = cos(u_center.y), s = sin(u_center.y);
    vec3 q = vec3(p.x, p.y * c - p.z * s, p.y * s + p.z * c);
    if (alt > 0.0 && length(q.xy) > 1.0) q.z = max(q.z, 0.0);
    return vec3(mix(flat_pos, q.xy, u_morph) * u_scale, q.z + 2.5 * (1.0 - u_morph));
}

vec4 clip(vec2 pixel) { return vec4(pixel / (u_viewport * 0.5), 0.0, 1.0); }
";

const BACKGROUND_VS: &str = r"
void main() {
    vec2 p = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0);
    gl_Position = vec4(p, 0.0, 1.0);
}
";

const BACKGROUND_FS: &str = r"
uniform vec2 u_viewport;
uniform float u_scale;
uniform float u_morph;
uniform float u_pixel_ratio;
out vec4 color;

float hash(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

void main() {
    vec2 p = gl_FragCoord.xy - u_viewport * 0.5;
    vec3 c = mix(vec3(0.022, 0.034, 0.062), vec3(0.008, 0.012, 0.026),
                 clamp(length(p) / length(u_viewport) * 1.6, 0.0, 1.0));
    // Stars, at most one for each cell.
    vec2 cell = gl_FragCoord.xy / (22.0 * u_pixel_ratio);
    vec2 id = floor(cell);
    float h = hash(id + 7.0);
    if (h > 0.82) {
        vec2 at = vec2(hash(id + 1.3), hash(id + 5.7)) * 0.8 + 0.1;
        float d = length((cell - id - at) * 22.0);
        c += vec3(0.75, 0.85, 1.0) * (1.0 - smoothstep(0.3, 1.1, d)) * (h - 0.80) * 3.2;
    }
    // The atmosphere around the globe.
    float r = length(p) / u_scale;
    float halo = exp(-max(r - 1.0, 0.0) * 14.0) * 0.55 + exp(-max(r - 1.0, 0.0) * 4.0) * 0.14;
    c += vec3(0.16, 0.48, 0.95) * halo * u_morph;
    color = vec4(c, 1.0);
}
";

const SURFACE_VS: &str = r"
layout(location = 0) in vec2 a_pos; // longitude relative to the center, latitude
out vec2 v_rel;
out float v_facing;
out vec2 v_pixel;
void main() {
    vec3 p = project(a_pos.x, a_pos.y, 0.0);
    v_rel = a_pos;
    v_facing = p.z;
    v_pixel = p.xy;
    gl_Position = clip(p.xy);
}
";

const SURFACE_FS: &str = r"
const float PI = 3.14159265358979;
const int MAX_DISCS = 32;
uniform vec2 u_center;
uniform float u_scale;
uniform float u_morph;
uniform sampler2D u_land;
uniform vec3 u_sun;
uniform float u_night;
uniform vec4 u_discs[MAX_DISCS]; // unit vector and radius
uniform float u_disc_selected[MAX_DISCS];
uniform int u_disc_count;
in vec2 v_rel;
in float v_facing;
in vec2 v_pixel;
out vec4 color;

float grid(float degrees, float cell, float width) {
    float d = abs(fract(degrees / cell - 0.5) - 0.5) * cell;
    return 1.0 - smoothstep(0.0, width, d);
}

void main() {
    if (v_facing < 0.0) discard;
    float lon = v_rel.x + u_center.x, lat = v_rel.y;
    float px = 57.29578 / u_scale; // degrees for each pixel
    float land = (texture(u_land, vec2(lon / (2.0 * PI) + 0.5, 0.5 - lat / PI)).r - 0.5) * 4.0;
    float edge = max(px * 0.8, 0.012);
    float is_land = smoothstep(-edge, edge, land);

    vec3 sea = mix(vec3(0.030, 0.070, 0.135), vec3(0.055, 0.155, 0.255),
                   exp(-max(-land, 0.0) * 1.6));
    vec3 ground = mix(vec3(0.150, 0.225, 0.270), vec3(0.105, 0.165, 0.205),
                      smoothstep(0.0, 1.6, land));
    float lat_deg = lat * 57.29578;
    float lon_width = px * 1.2 / max(cos(lat), 0.05);
    float lines = max(grid(lat_deg, 15.0, px * 1.2),
                      grid(lon * 57.29578, 15.0, lon_width) * step(abs(lat_deg), 75.5));
    sea += vec3(0.10, 0.20, 0.30) * lines * 0.22;
    vec3 c = mix(sea, ground, is_land);

    vec3 n = vec3(cos(lat) * cos(lon), cos(lat) * sin(lon), sin(lat));
    float day = smoothstep(-0.14, 0.16, dot(n, u_sun));
    c *= mix(1.0, mix(0.55, 1.28, day), u_night);

    for (int i = 0; i < u_disc_count; i++) {
        float d = length(n - u_discs[i].xyz) - u_discs[i].w;
        float w = 1.4 / u_scale;
        float inside = 1.0 - smoothstep(-w, w, d);
        float ring = 1.0 - smoothstep(0.0, w, abs(d));
        vec3 tint = mix(vec3(1.0, 0.80, 0.25), vec3(0.35, 1.0, 0.55), u_disc_selected[i]);
        c = mix(c, tint, inside * 0.10 + ring * 0.45);
    }

    // Shade the limb, and add a blue rim where the atmosphere is thickest.
    float facing = clamp(v_facing, 0.0, 1.0);
    vec3 lit = c * mix(0.45, 1.0, pow(facing, 0.45))
             + vec3(0.14, 0.42, 0.85) * pow(1.0 - facing, 3.5) * 0.75;
    c = mix(c, lit, u_morph);
    float alpha = u_morph < 0.999 ? 1.0 : clamp(u_scale - length(v_pixel) + 0.5, 0.0, 1.0);
    color = vec4(c * alpha, alpha);
}
";

/// Draws a segment as a quad with a constant width in pixels.
const LINE_VS: &str = r"
layout(location = 0) in vec4 a_line; // two pairs of longitude and latitude
uniform float u_width;
out float v_across;
out float v_facing;
void main() {
    vec4 line = a_line * vec4(PI, PI / 2.0, PI, PI / 2.0);
    float rel_a = wrap_pi(line.x - u_center.x);
    float rel_b = rel_a + wrap_pi(line.z - line.x);
    vec3 a = project(rel_a, line.y, 0.0);
    vec3 b = project(rel_b, line.w, 0.0);
    vec2 dir = b.xy - a.xy;
    float len = length(dir);
    dir = len > 1e-5 ? dir / len : vec2(1.0, 0.0);
    float along = float(gl_VertexID / 2), side = float(gl_VertexID % 2) * 2.0 - 1.0;
    float w = u_width * 0.5 + 1.0;
    vec3 p = mix(a, b, along);
    v_across = side * w;
    v_facing = p.z;
    p.xy += vec2(-dir.y, dir.x) * side * w + dir * (along * 2.0 - 1.0) * 0.5;
    gl_Position = min(a.z, b.z) < 0.0 ? vec4(2.0, 2.0, 2.0, 1.0) : clip(p.xy);
}
";

const LINE_FS: &str = r"
uniform float u_width;
uniform vec4 u_color;
uniform float u_morph;
in float v_across;
in float v_facing;
out vec4 color;
void main() {
    float a = clamp(u_width * 0.5 + 0.5 - abs(v_across), 0.0, 1.0) * u_color.a;
    a *= mix(1.0, smoothstep(0.0, 0.25, v_facing), u_morph);
    color = vec4(u_color.rgb * a, a);
}
";

const CITY_VS: &str = r"
layout(location = 0) in vec3 a_city; // longitude, latitude, size from 0 to 1
uniform vec3 u_sun;
uniform float u_pixel_ratio;
out vec2 v_corner;
out float v_light;
void main() {
    float rel = wrap_pi(a_city.x - u_center.x);
    vec3 p = project(rel, a_city.y, 0.0);
    vec3 n = vec3(cos(a_city.y) * cos(a_city.x), cos(a_city.y) * sin(a_city.x), sin(a_city.y));
    float night = 1.0 - smoothstep(-0.16, 0.06, dot(n, u_sun));
    v_corner = vec2(float(gl_VertexID % 2), float(gl_VertexID / 2)) * 2.0 - 1.0;
    float zoom = clamp(u_scale / u_pixel_ratio / 500.0, 0.6, 2.2);
    float size = (1.0 + 3.6 * a_city.z) * zoom * u_pixel_ratio;
    v_light = night * (0.12 + 0.88 * a_city.z * a_city.z) * clamp(zoom, 0.55, 1.0);
    bool hidden = p.z < 0.05 || night < 0.01;
    gl_Position = hidden ? vec4(2.0, 2.0, 2.0, 1.0) : clip(p.xy + v_corner * size);
}
";

const CITY_FS: &str = r"
in vec2 v_corner;
in float v_light;
out vec4 color;
void main() {
    float d = dot(v_corner, v_corner);
    color = vec4(vec3(1.0, 0.76, 0.38) * exp(-d * 3.5) * step(d, 1.0) * v_light, 0.0);
}
";

/// Draws a segment of a route line with a wide glow.
const ARC_VS: &str = r"
layout(location = 0) in vec3 a_from; // longitude, latitude, altitude
layout(location = 1) in vec3 a_to;
layout(location = 2) in vec3 a_color;
layout(location = 3) in vec2 a_t; // progress along the leg
uniform float u_width;
uniform float u_lift; // 1 for the arc, 0 for its shadow on the ground
out vec3 v_color;
out float v_across;
out float v_t;
out float v_facing;
void main() {
    float rel_a = wrap_pi(a_from.x - u_center.x);
    float rel_b = rel_a + wrap_pi(a_to.x - a_from.x);
    vec3 a = project(rel_a, a_from.y, a_from.z * u_lift);
    vec3 b = project(rel_b, a_to.y, a_to.z * u_lift);
    vec2 dir = b.xy - a.xy;
    float len = length(dir);
    dir = len > 1e-5 ? dir / len : vec2(1.0, 0.0);
    float along = float(gl_VertexID / 2), side = float(gl_VertexID % 2) * 2.0 - 1.0;
    vec3 p = mix(a, b, along);
    v_color = a_color;
    v_across = side;
    v_t = mix(a_t.x, a_t.y, along);
    v_facing = p.z;
    gl_Position = clip(p.xy + vec2(-dir.y, dir.x) * side * u_width);
}
";

const ARC_FS: &str = r"
uniform float u_width;
uniform float u_lift;
uniform float u_time;
uniform float u_animate;
in vec3 v_color;
in float v_across;
in float v_t;
in float v_facing;
out vec4 color;
void main() {
    if (v_facing < 0.0) discard;
    float d = abs(v_across);
    if (u_lift < 0.5) {
        float a = (1.0 - smoothstep(0.05, 0.35, d)) * 0.35;
        color = vec4(vec3(0.0), a);
        return;
    }
    float core = 1.0 - smoothstep(0.10, 0.10 + 1.6 / u_width, d);
    float glow = exp(-d * d * 7.0) * (1.0 - d);
    // A pulse travels from each hop to the next, trailing a tail.
    float behind = fract(u_time * 0.45 - v_t);
    float pulse = exp(-behind * 9.0) * u_animate;
    vec3 c = v_color * (core * 0.80 + glow * (0.38 + pulse * 0.9));
    c += mix(v_color, vec3(1.0), 0.75) * core * pulse;
    color = vec4(c, core * 0.75);
}
";

struct Program {
    id: glow::Program,
    uniforms: RefCell<HashMap<&'static str, Option<glow::UniformLocation>>>,
}

impl Program {
    fn new(gl: &glow::Context, common: bool, vertex: &str, fragment: &str) -> anyhow::Result<Self> {
        let version = gl.version();
        let header = if version.is_embedded {
            "#version 300 es\nprecision highp float;\nprecision highp int;\n"
        } else {
            "#version 330 core\n"
        };
        let common = if common { COMMON } else { "" };
        // SAFETY: the GL context is current, as required for all functions in this module.
        unsafe {
            let id = gl.create_program().map_err(|e| anyhow!(e))?;
            for (kind, source) in [
                (glow::VERTEX_SHADER, format!("{header}{common}{vertex}")),
                (glow::FRAGMENT_SHADER, format!("{header}{fragment}")),
            ] {
                let shader = gl.create_shader(kind).map_err(|e| anyhow!(e))?;
                gl.shader_source(shader, &source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    return Err(anyhow!("shader: {}", gl.get_shader_info_log(shader)));
                }
                gl.attach_shader(id, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(id);
            if !gl.get_program_link_status(id) {
                return Err(anyhow!("shader program: {}", gl.get_program_info_log(id)));
            }
            Ok(Self {
                id,
                uniforms: RefCell::default(),
            })
        }
    }

    fn set(&self, gl: &glow::Context, name: &'static str, values: &[f32]) {
        let mut uniforms = self.uniforms.borrow_mut();
        // SAFETY: the location belongs to this program, which is in use.
        unsafe {
            let location = uniforms
                .entry(name)
                .or_insert_with(|| gl.get_uniform_location(self.id, name))
                .as_ref();
            match *values {
                [x] => gl.uniform_1_f32(location, x),
                [x, y] => gl.uniform_2_f32(location, x, y),
                [x, y, z] => gl.uniform_3_f32(location, x, y, z),
                [x, y, z, w] => gl.uniform_4_f32(location, x, y, z, w),
                _ => unreachable!("unsupported uniform size"),
            }
        }
    }
}

/// A vertex buffer along with its layout.
struct Mesh {
    vao: glow::VertexArray,
    buffer: glow::Buffer,
    count: i32,
}

impl Mesh {
    /// Attributes are given as number of components, all floats unless `shorts` is set, in which
    /// case they are normalized 16 bit integers.
    fn new(
        gl: &glow::Context,
        attributes: &[i32],
        instanced: bool,
        shorts: bool,
    ) -> anyhow::Result<Self> {
        let (kind, size) = if shorts {
            (glow::SHORT, 2)
        } else {
            (glow::FLOAT, 4)
        };
        let stride = attributes.iter().sum::<i32>() * size;
        // SAFETY: plain object creation, the layout matches the data given to `upload`.
        unsafe {
            let vao = gl.create_vertex_array().map_err(|e| anyhow!(e))?;
            let buffer = gl.create_buffer().map_err(|e| anyhow!(e))?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            let mut offset = 0;
            for (index, &components) in (0..).zip(attributes) {
                gl.enable_vertex_attrib_array(index);
                gl.vertex_attrib_pointer_f32(index, components, kind, shorts, stride, offset);
                gl.vertex_attrib_divisor(index, u32::from(instanced));
                offset += components * size;
            }
            Ok(Self {
                vao,
                buffer,
                count: 0,
            })
        }
    }

    fn upload(&mut self, gl: &glow::Context, bytes: &[u8], count: usize) {
        // SAFETY: the buffer is owned by this mesh.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffer));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
        }
        self.count = i32::try_from(count).expect("vertex count");
    }

    /// Draw a quad for each instance.
    fn draw_quads(&self, gl: &glow::Context) {
        if self.count > 0 {
            // SAFETY: `count` instances were uploaded.
            unsafe {
                gl.bind_vertex_array(Some(self.vao));
                gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, self.count);
            }
        }
    }
}

/// What to render apart from the camera.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    /// Device pixels for each application pixel.
    pub pixel_ratio: f64,
    /// Seconds, for the animation of the route.
    pub time: f64,
    pub animate: bool,
    pub day_night: bool,
    /// Longitude and latitude in radians at which the sun is in the zenith.
    pub sun: (f64, f64),
}

pub struct Renderer {
    gl: glow::Context,
    background: Program,
    surface: Program,
    line: Program,
    city: Program,
    arc: Program,
    empty: glow::VertexArray,
    globe: Mesh,
    coast: Mesh,
    borders: Mesh,
    cities: Mesh,
    arcs: Mesh,
    land: glow::Texture,
    discs: Vec<f32>,
    selected_discs: Vec<f32>,
}

const ARC_STEPS: u16 = 72;
const MAX_DISCS: usize = 32;

impl Renderer {
    /// Create the renderer for the current GL context.
    pub fn new() -> anyhow::Result<Self> {
        let library = epoxy()?;
        // SAFETY: a GL context is current, and libepoxy resolves functions for it.
        let gl =
            unsafe { glow::Context::from_loader_function(|name| epoxy_function(library, name)) };
        let mut globe = Mesh::new(&gl, &[2], false, false)?;
        let mesh = globe_mesh();
        globe.upload(&gl, &float_bytes(&mesh), mesh.len() / 2);
        let mut cities = Mesh::new(&gl, &[3], true, false)?;
        let lights = city_lights();
        cities.upload(&gl, &float_bytes(&lights), lights.len() / 3);
        // SAFETY: plain object creation.
        let empty = unsafe { gl.create_vertex_array().map_err(|e| anyhow!(e))? };
        Ok(Self {
            background: Program::new(&gl, false, BACKGROUND_VS, BACKGROUND_FS)?,
            surface: Program::new(&gl, true, SURFACE_VS, SURFACE_FS)?,
            line: Program::new(&gl, true, LINE_VS, LINE_FS)?,
            city: Program::new(&gl, true, CITY_VS, CITY_FS)?,
            arc: Program::new(&gl, true, ARC_VS, ARC_FS)?,
            empty,
            globe,
            coast: line_mesh(&gl, include_bytes!("../../assets/coast.bin"))?,
            borders: line_mesh(&gl, include_bytes!("../../assets/borders.bin"))?,
            cities,
            arcs: Mesh::new(&gl, &[3, 3, 3, 2], true, false)?,
            land: land_texture(&gl)?,
            discs: Vec::new(),
            selected_discs: Vec::new(),
            gl,
        })
    }

    /// Update the geometry of the route and the accuracy radius of each location.
    pub fn set_scene(&mut self, scene: &Scene) {
        let mut data: Vec<f32> = Vec::new();
        for leg in &scene.legs {
            let points = arc(leg, ARC_STEPS);
            for (i, pair) in points.windows(2).enumerate() {
                data.extend(pair[0]);
                data.extend(pair[1]);
                data.extend(leg.latency.color());
                data.extend([i, i + 1].map(|i| i as f32 / f32::from(ARC_STEPS)));
            }
        }
        self.arcs
            .upload(&self.gl, &float_bytes(&data), data.len() / 11);

        self.discs.clear();
        self.selected_discs.clear();
        // Keep the selected location, should there be more than fit.
        let mut entries: Vec<_> = scene.entries.iter().collect();
        entries.sort_by_key(|entry| !scene.is_selected(entry));
        for entry in entries.into_iter().take(MAX_DISCS) {
            let center = unit(entry.longitude.to_radians(), entry.latitude.to_radians());
            self.discs.extend(center.map(|v| v as f32));
            self.discs.push(f32::from(entry.radius) / 6371.0);
            self.selected_discs
                .push(f32::from(u8::from(scene.is_selected(entry))));
        }
    }

    /// Render to the bound framebuffer. The camera is in application pixels.
    pub fn render(&self, camera: &Camera, frame: &Frame) {
        let gl = &self.gl;
        let mut viewport = [0; 4];
        // SAFETY: the context which the objects belong to is current.
        unsafe {
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        }
        let ratio = frame.pixel_ratio as f32;
        let scale = (camera.scale * frame.pixel_ratio) as f32;
        let size = [viewport[2] as f32, viewport[3] as f32];
        let sun = unit(frame.sun.0, frame.sun.1).map(|v| v as f32);
        let morph = camera.morph as f32;
        let start = |program: &Program| {
            // SAFETY: as above.
            unsafe { gl.use_program(Some(program.id)) };
            program.set(gl, "u_viewport", &size);
            program.set(gl, "u_scale", &[scale]);
            program.set(gl, "u_morph", &[morph]);
            program.set(gl, "u_center", &[camera.lon as f32, camera.lat as f32]);
        };

        start(&self.background);
        self.background.set(gl, "u_pixel_ratio", &[ratio]);
        // SAFETY: the vertices are generated in the shader.
        unsafe {
            gl.bind_vertex_array(Some(self.empty));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }

        // The flat map repeats as often as needed to fill the view.
        let half = f64::from(viewport[2]) / 2.0 / f64::from(scale) / std::f64::consts::TAU;
        let copies = if camera.morph > 0.0 {
            0
        } else {
            (half - 0.5).ceil().clamp(0.0, 4.0) as i32
        };
        for copy in -copies..=copies {
            let copy = [copy as f32];
            start(&self.surface);
            self.surface.set(gl, "u_copy", &copy);
            self.surface.set(gl, "u_sun", &sun);
            self.surface
                .set(gl, "u_night", &[f32::from(u8::from(frame.day_night))]);
            // SAFETY: the arrays in the shader hold `MAX_DISCS` elements.
            unsafe {
                let location = |name| gl.get_uniform_location(self.surface.id, name);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.land));
                gl.uniform_1_i32(location("u_land").as_ref(), 0);
                let count = i32::try_from(self.selected_discs.len()).unwrap_or(0);
                gl.uniform_1_i32(location("u_disc_count").as_ref(), count);
                if count > 0 {
                    gl.uniform_4_f32_slice(location("u_discs").as_ref(), &self.discs);
                    gl.uniform_1_f32_slice(
                        location("u_disc_selected").as_ref(),
                        &self.selected_discs,
                    );
                }
                gl.bind_vertex_array(Some(self.globe.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, self.globe.count);
            }

            start(&self.line);
            self.line.set(gl, "u_copy", &copy);
            self.line.set(gl, "u_width", &[1.0 * ratio]);
            // Fine lines turn into clutter when zoomed out.
            let detail = (camera.scale as f32 / 700.0).clamp(0.35, 1.0);
            let border = [0.42, 0.55, 0.64, 0.46 * detail];
            self.line.set(gl, "u_color", &border);
            self.borders.draw_quads(gl);
            self.line
                .set(gl, "u_color", &[0.42, 0.74, 0.88, 0.70 * detail]);
            self.coast.draw_quads(gl);

            if frame.day_night {
                start(&self.city);
                self.city.set(gl, "u_copy", &copy);
                self.city.set(gl, "u_sun", &sun);
                self.city.set(gl, "u_pixel_ratio", &[ratio]);
                self.cities.draw_quads(gl);
            }
        }
        for copy in -copies..=copies {
            start(&self.arc);
            self.arc.set(gl, "u_copy", &[copy as f32]);
            self.arc.set(gl, "u_time", &[(frame.time % 1000.0) as f32]);
            self.arc
                .set(gl, "u_animate", &[f32::from(u8::from(frame.animate))]);
            self.arc.set(gl, "u_width", &[11.0 * ratio]);
            for lift in [0.0, 1.0] {
                self.arc.set(gl, "u_lift", &[lift]);
                self.arcs.draw_quads(gl);
            }
        }
        // SAFETY: as above.
        unsafe {
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }
}

/// GTK uses libepoxy already, which provides each function as a variable holding a pointer.
fn epoxy() -> anyhow::Result<&'static libloading::Library> {
    static LIBRARY: OnceLock<Option<libloading::Library>> = OnceLock::new();
    LIBRARY
        // SAFETY: libepoxy is already loaded by GTK.
        .get_or_init(|| unsafe { libloading::Library::new("libepoxy.so.0").ok() })
        .as_ref()
        .context("libepoxy is not available")
}

fn epoxy_function(library: &libloading::Library, name: &str) -> *const c_void {
    // SAFETY: the symbols are pointers to functions, valid as long as the library is loaded.
    unsafe {
        library
            .get::<*const *const c_void>(format!("epoxy_{name}\0").as_bytes())
            .map_or(std::ptr::null(), |variable| **variable)
    }
}

fn float_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

/// Triangles covering all longitudes relative to the center, and all latitudes.
fn globe_mesh() -> Vec<f32> {
    use std::f32::consts::PI;
    const COLUMNS: u16 = 240;
    const ROWS: u16 = 120;
    let point = |x: u16, y: u16| {
        [
            (f32::from(x) / f32::from(COLUMNS) * 2.0 - 1.0) * PI,
            (f32::from(y) / f32::from(ROWS) - 0.5) * PI,
        ]
    };
    let mut vertices = Vec::new();
    for y in 0..ROWS {
        for x in 0..COLUMNS {
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (0, 1), (1, 0), (1, 1)] {
                vertices.extend(point(x + dx, y + dy));
            }
        }
    }
    vertices
}

/// Turn the polylines written by `tools/build_assets.py` into separate segments.
fn line_segments(bytes: &[u8]) -> Vec<i16> {
    let mut shorts = bytes[4..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b));
    let mut segments = Vec::new();
    while let Some(count) = shorts.next() {
        let points: Vec<_> = (0..count.cast_unsigned())
            .filter_map(|_| Some([shorts.next()?, shorts.next()?]))
            .collect();
        for pair in points.windows(2) {
            segments.extend(pair[0]);
            segments.extend(pair[1]);
        }
    }
    segments
}

fn line_mesh(gl: &glow::Context, bytes: &[u8]) -> anyhow::Result<Mesh> {
    let segments = line_segments(bytes);
    let bytes: Vec<u8> = segments.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let mut mesh = Mesh::new(gl, &[4], true, true)?;
    mesh.upload(gl, &bytes, segments.len() / 4);
    Ok(mesh)
}

fn city_lights() -> Vec<f32> {
    super::overlay::places()
        .iter()
        .flat_map(|place| {
            // From villages to cities with more than ten million people.
            let size = ((place.population.max(1.0).log10() - 3.5) / 3.7).clamp(0.0, 1.0);
            [place.lon as f32, place.lat as f32, size as f32]
        })
        .collect()
}

fn land_texture(gl: &glow::Context) -> anyhow::Result<glow::Texture> {
    let bytes = include_bytes!("../../assets/land_sdf.png");
    let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes[..])).read_info()?;
    let mut pixels = vec![0; reader.output_buffer_size().context("image size")?];
    let info = reader.next_frame(&mut pixels)?;
    // SAFETY: `pixels` holds one byte for each pixel, without padding.
    unsafe {
        let texture = gl.create_texture().map_err(|e| anyhow!(e))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::R8 as i32,
            i32::try_from(info.width)?,
            i32::try_from(info.height)?,
            0,
            glow::RED,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&pixels)),
        );
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        for (parameter, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::REPEAT),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
        }
        Ok(texture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_are_complete() {
        for bytes in [
            &include_bytes!("../../assets/coast.bin")[..],
            &include_bytes!("../../assets/borders.bin")[..],
        ] {
            let polylines = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
            let shorts = (bytes.len() - 4) / 2;
            let points = (shorts - polylines) / 2;
            assert_eq!(line_segments(bytes).len(), (points - polylines) * 4);
        }
        assert!(city_lights().len() > 7000 * 3);
    }
}
