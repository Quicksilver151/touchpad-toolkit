//! Minimal egui 0.29 → GLES3 painter for transparent HUD overlays (adapted from the
//! owner's fountain-of-colors painter).

use std::collections::HashMap;

use egui::epaint::{ImageDelta, Primitive};
use egui::{ClippedPrimitive, Color32, ImageData, Rect, TextureFilter, TextureId, TexturesDelta};
use glow::HasContext;

const EGUI_VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_tc;
layout(location = 2) in vec4 a_srgba;
uniform vec2 u_screen_size;
out vec2 v_tc;
out vec4 v_rgba;
void main() {
    gl_Position = vec4(2.0 * a_pos.x / u_screen_size.x - 1.0,
                       1.0 - 2.0 * a_pos.y / u_screen_size.y, 0.0, 1.0);
    v_tc = a_tc;
    v_rgba = a_srgba;
}
"#;

const EGUI_FRAGMENT_SHADER: &str = r#"#version 300 es
precision mediump float;
in vec2 v_tc;
in vec4 v_rgba;
uniform sampler2D u_sampler;
out vec4 f_color;
void main() {
    f_color = v_rgba * texture(u_sampler, v_tc);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct UiVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [u8; 4],
}

pub struct EguiPainter {
    program: glow::Program,
    u_screen_size: glow::UniformLocation,
    u_sampler: glow::UniformLocation,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    textures: HashMap<TextureId, glow::Texture>,
    vertices: Vec<UiVertex>,
    indices: Vec<u32>,
    texture_bytes: Vec<u8>,
}

fn compile_gl_shader(gl: &glow::Context, kind: u32, source: &str) -> Result<glow::Shader, String> {
    let shader = unsafe {
        gl.create_shader(kind)
            .map_err(|e| format!("egui shader create: {e}"))?
    };
    unsafe {
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if gl.get_shader_compile_status(shader) {
            Ok(shader)
        } else {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            Err(format!("egui shader compile failed:\n{log}"))
        }
    }
}

fn texture_filter(filter: TextureFilter) -> i32 {
    match filter {
        TextureFilter::Nearest => glow::NEAREST as i32,
        TextureFilter::Linear => glow::LINEAR as i32,
    }
}

fn set_clip_rect(gl: &glow::Context, [width_px, height_px]: [u32; 2], ppp: f32, clip: Rect) {
    let min_x = (ppp * clip.min.x).round().clamp(0.0, width_px as f32) as i32;
    let min_y = (ppp * clip.min.y).round().clamp(0.0, height_px as f32) as i32;
    let max_x = (ppp * clip.max.x)
        .round()
        .clamp(min_x as f32, width_px as f32) as i32;
    let max_y = (ppp * clip.max.y)
        .round()
        .clamp(min_y as f32, height_px as f32) as i32;
    unsafe {
        gl.scissor(
            min_x,
            height_px as i32 - max_y,
            max_x - min_x,
            max_y - min_y,
        );
    }
}

impl EguiPainter {
    /// # Safety
    /// The caller must pass a current glow context owned by the active EGL surface (new).
    pub unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        unsafe {
            let vertex = compile_gl_shader(gl, glow::VERTEX_SHADER, EGUI_VERTEX_SHADER)?;
            let fragment = match compile_gl_shader(gl, glow::FRAGMENT_SHADER, EGUI_FRAGMENT_SHADER)
            {
                Ok(s) => s,
                Err(e) => {
                    gl.delete_shader(vertex);
                    return Err(e);
                }
            };
            let program = match gl.create_program() {
                Ok(p) => p,
                Err(e) => {
                    gl.delete_shader(vertex);
                    gl.delete_shader(fragment);
                    return Err(format!("egui program: {e}"));
                }
            };
            gl.attach_shader(program, vertex);
            gl.attach_shader(program, fragment);
            gl.link_program(program);
            let linked = gl.get_program_link_status(program);
            let log = if linked {
                String::new()
            } else {
                gl.get_program_info_log(program)
            };
            gl.detach_shader(program, vertex);
            gl.detach_shader(program, fragment);
            gl.delete_shader(vertex);
            gl.delete_shader(fragment);
            if !linked {
                gl.delete_program(program);
                return Err(format!("egui shader link failed:\n{log}"));
            }
            let u_screen_size = gl
                .get_uniform_location(program, "u_screen_size")
                .ok_or("egui shader missing u_screen_size")?;
            let u_sampler = gl
                .get_uniform_location(program, "u_sampler")
                .ok_or("egui shader missing u_sampler")?;
            let vao = gl
                .create_vertex_array()
                .map_err(|e| format!("egui vao: {e}"))?;
            let vbo = gl.create_buffer().map_err(|e| format!("egui vbo: {e}"))?;
            let ebo = gl.create_buffer().map_err(|e| format!("egui ebo: {e}"))?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 20, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 20, 8);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 4, glow::UNSIGNED_BYTE, true, 20, 16);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            Ok(Self {
                program,
                u_screen_size,
                u_sampler,
                vao,
                vbo,
                ebo,
                textures: HashMap::new(),
                vertices: Vec::new(),
                indices: Vec::new(),
                texture_bytes: Vec::new(),
            })
        }
    }

    /// # Safety
    /// The caller must pass a current glow context owned by the active EGL surface (destroy).
    pub unsafe fn destroy(&mut self, gl: &glow::Context) {
        unsafe {
            for (_, t) in self.textures.drain() {
                gl.delete_texture(t);
            }
            gl.delete_buffer(self.ebo);
            gl.delete_buffer(self.vbo);
            gl.delete_vertex_array(self.vao);
            gl.delete_program(self.program);
        }
    }

    /// # Safety
    /// The caller must pass a current glow context owned by the active EGL surface (paint).
    pub unsafe fn paint(
        &mut self,
        gl: &glow::Context,
        screen_px: [u32; 2],
        ppp: f32,
        primitives: &[ClippedPrimitive],
        deltas: &TexturesDelta,
    ) {
        unsafe {
            for (id, delta) in &deltas.set {
                self.set_texture(gl, *id, delta);
            }
            let [w, h] = screen_px;
            gl.viewport(0, 0, w as i32, h as i32);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::SCISSOR_TEST);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.color_mask(true, true, true, true);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_2_f32(Some(&self.u_screen_size), w as f32 / ppp, h as f32 / ppp);
            gl.uniform_1_i32(Some(&self.u_sampler), 0);
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ebo));
            for primitive in primitives {
                set_clip_rect(gl, screen_px, ppp, primitive.clip_rect);
                let Primitive::Mesh(mesh) = &primitive.primitive else {
                    continue;
                };
                if mesh.indices.is_empty() {
                    continue;
                }
                let Some(texture) = self.textures.get(&mesh.texture_id).copied() else {
                    continue;
                };
                self.vertices.clear();
                self.vertices.reserve(mesh.vertices.len());
                for v in &mesh.vertices {
                    self.vertices.push(UiVertex {
                        pos: [v.pos.x, v.pos.y],
                        uv: [v.uv.x, v.uv.y],
                        color: v.color.to_array(),
                    });
                }
                self.indices.clear();
                self.indices.extend_from_slice(&mesh.indices);
                let vb = std::slice::from_raw_parts(
                    self.vertices.as_ptr().cast::<u8>(),
                    self.vertices.len() * std::mem::size_of::<UiVertex>(),
                );
                let ib = std::slice::from_raw_parts(
                    self.indices.as_ptr().cast::<u8>(),
                    self.indices.len() * std::mem::size_of::<u32>(),
                );
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, vb, glow::STREAM_DRAW);
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, ib, glow::STREAM_DRAW);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.draw_elements(
                    glow::TRIANGLES,
                    self.indices.len() as i32,
                    glow::UNSIGNED_INT,
                    0,
                );
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            gl.use_program(None);
            gl.disable(glow::SCISSOR_TEST);
            for id in &deltas.free {
                if let Some(t) = self.textures.remove(id) {
                    gl.delete_texture(t);
                }
            }
        }
    }

    unsafe fn set_texture(&mut self, gl: &glow::Context, id: TextureId, delta: &ImageDelta) {
        unsafe {
            let texture = *self
                .textures
                .entry(id)
                .or_insert_with(|| gl.create_texture().expect("egui texture allocation"));
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            let opts = delta.options;
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                texture_filter(opts.magnification),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                texture_filter(opts.minification),
            );
            let wrap = if matches!(opts.wrap_mode, egui::TextureWrapMode::ClampToEdge) {
                glow::CLAMP_TO_EDGE
            } else {
                glow::REPEAT
            };
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, wrap as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, wrap as i32);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            self.texture_bytes.clear();
            let size = match &delta.image {
                ImageData::Color(image) => {
                    self.texture_bytes.reserve(image.pixels.len() * 4);
                    for p in &image.pixels {
                        self.texture_bytes.extend_from_slice(&p.to_array());
                    }
                    image.size
                }
                ImageData::Font(image) => {
                    self.texture_bytes.reserve(image.pixels.len() * 4);
                    for p in image.srgba_pixels(None) {
                        self.texture_bytes.extend_from_slice(&p.to_array());
                    }
                    image.size
                }
            };
            let (tw, th) = (size[0] as i32, size[1] as i32);
            match delta.pos {
                Some([x, y]) => gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    x as i32,
                    y as i32,
                    tw,
                    th,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&self.texture_bytes)),
                ),
                None => gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    tw,
                    th,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&self.texture_bytes)),
                ),
            }
        }
    }
}

pub fn parse_hex_color(hex: &str) -> Color32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        )
    {
        return Color32::from_rgb(r, g, b);
    }
    Color32::from_rgb(0x89, 0xb4, 0xfa)
}
