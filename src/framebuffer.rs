#[derive(Clone, Copy)]
pub struct Char {
    pub ch: char,
    pub fg_color: Option<(u8, u8, u8)>,
    pub bg_color: Option<(u8, u8, u8)>,
}

pub struct Framebuffer {
    buffer: Vec<Vec<Char>>,
    size: (usize, usize),
}

impl Framebuffer {
    pub fn new(w: usize, h: usize) -> Self {
        let mut fb = Framebuffer {
            buffer: Vec::new(),
            size: (w, h),
        };
        fb.resize(w, h);
        fb
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        self.buffer.clear();
        for _ in 0..h {
            let mut line = Vec::new();
            for _ in 0..w {
                line.push(Char {
                    ch: ' ',
                    fg_color: None,
                    bg_color: None,
                });
            }
            self.buffer.push(line);
        }
        self.size = (w, h);
    }

    pub fn putc(
        &mut self,
        c: char,
        x: usize,
        y: usize,
        fg_color: Option<(u8, u8, u8)>,
        bg_color: Option<(u8, u8, u8)>,
    ) {
        if let Some(line) = self.buffer.get_mut(y)
            && let Some(t) = line.get_mut(x)
        {
            *t = Char {
                ch: c,
                fg_color,
                bg_color,
            };
        }
    }

    pub fn clear(&mut self) {
        for y in 0..self.size.1 {
            for x in 0..self.size.0 {
                self.putc(' ', x, y, None, None);
            }
        }
    }

    pub fn putstr(
        &mut self,
        str: &str,
        mut x: usize,
        y: usize,
        fg_color: Option<(u8, u8, u8)>,
        bg_color: Option<(u8, u8, u8)>,
    ) {
        for c in str.chars() {
            self.putc(c, x, y, fg_color, bg_color);
            x += 1;
        }
    }

    pub fn as_ansi_escaped_vec(&mut self) -> Vec<u8> {
        let mut buffer: Vec<u8> = Vec::new();
        let mut current_fg_color: (u8, u8, u8) = (255, 255, 255);
        let mut current_bg_color: (u8, u8, u8) = (0, 0, 0);
        let mut bytes = [0; 4];

        for line in &self.buffer {
            // https://github.com/contour-terminal/vt-extensions/blob/master/synchronized-output.md
            buffer.extend_from_slice(b"\x1b[?2026h\r\n");
            for c in line {
                if c.fg_color != Some(current_fg_color) {
                    current_fg_color = c.fg_color.unwrap_or((255, 255, 255));
                    buffer.extend_from_slice(
                        format!(
                            "\x1b[38;2;{};{};{}m",
                            current_fg_color.0, current_fg_color.1, current_fg_color.2
                        )
                        .as_bytes(),
                    );
                }

                if c.bg_color != Some(current_bg_color) {
                    current_bg_color = c.bg_color.unwrap_or((0, 0, 0));
                    buffer.extend_from_slice(
                        format!(
                            "\x1b[48;2;{};{};{}m",
                            current_bg_color.0, current_bg_color.1, current_bg_color.2
                        )
                        .as_bytes(),
                    );
                }

                let num_bytes = c.ch.len_utf8();
                c.ch.encode_utf8(&mut bytes);
                buffer.extend_from_slice(&bytes[0..num_bytes]);
            }
        }

        buffer.extend_from_slice(b"\x1b[?2026l");
        buffer
    }
}
