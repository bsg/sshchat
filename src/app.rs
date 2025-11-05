use std::sync::Arc;

use crate::{Event, Message, Session, framebuffer::Framebuffer};

const RED: (u8, u8, u8) = (255, 0, 0);
const ORANGE: (u8, u8, u8) = (0xFF, 0x66, 0x00);

struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

struct Pane<'a> {
    framebuffer: &'a mut Framebuffer,
    rect: Rect,
    title: Option<&'a str>,
}

impl<'a> Pane<'a> {
    // @nocommit return builder
    pub fn new(framebuffer: &'a mut Framebuffer) -> Self {
        Self {
            framebuffer,
            rect: Rect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            title: None,
        }
    }

    pub fn with_pos(mut self, x: usize, y: usize) -> Self {
        self.rect.x = x;
        self.rect.y = y;
        self
    }

    pub fn with_title(mut self, title: &'a str) -> Self {
        self.title = Some(title);
        self
    }

    pub fn with_width(mut self, w: usize) -> Self {
        self.rect.w = w;
        self
    }

    pub fn with_height(mut self, h: usize) -> Self {
        self.rect.h = h;
        self
    }

    pub fn inner_width(&self) -> usize {
        self.rect.w - 2
    }

    pub fn inner_height(&self) -> usize {
        self.rect.h - 2
    }

    pub fn build(self) -> Self {
        self.framebuffer
            .putc('╭', self.rect.x, self.rect.y, Some(ORANGE), None);
        for x_offset in 1..self.rect.w - 1 {
            self.framebuffer
                .putc('─', self.rect.x + x_offset, self.rect.y, Some(ORANGE), None);
        }
        self.framebuffer.putc(
            '╮',
            self.rect.x + self.rect.w - 1,
            self.rect.y,
            Some(ORANGE),
            None,
        );
        for y_offset in 1..self.rect.h - 1 {
            self.framebuffer
                .putc('│', self.rect.x, self.rect.y + y_offset, Some(ORANGE), None);
            self.framebuffer.putc(
                '│',
                self.rect.x + self.rect.w - 1,
                self.rect.y + y_offset,
                Some(ORANGE),
                None,
            );
        }
        self.framebuffer.putc(
            '╰',
            self.rect.x,
            self.rect.y + self.rect.h - 1,
            Some(ORANGE),
            None,
        );
        for x_offset in 1..self.rect.w - 1 {
            self.framebuffer.putc(
                '─',
                self.rect.x + x_offset,
                self.rect.y + self.rect.h - 1,
                Some(ORANGE),
                None,
            );
        }
        self.framebuffer.putc(
            '╯',
            self.rect.x + self.rect.w - 1,
            self.rect.y + self.rect.h - 1,
            Some(ORANGE),
            None,
        );

        if let Some(title) = self.title {
            self.framebuffer
                .putstr(title, self.rect.x + 2, self.rect.y, Some(ORANGE), None);
        }

        self
    }

    pub fn putstr(
        &mut self,
        str: &str,
        x: usize,
        y: usize,
        fg_color: Option<(u8, u8, u8)>,
        bg_color: Option<(u8, u8, u8)>,
    ) {
        self.framebuffer.putstr(
            str,
            self.rect.x + x + 1,
            self.rect.y + y + 1,
            fg_color,
            bg_color,
        );
    }
}

pub async fn event_loop(session: &mut Session) {
    while let Some(event) = session.rx.as_mut().unwrap().recv().await {
        match event {
            Event::MessageReceived { msg } => {
                session.message_log.push(msg);
            }
            Event::Input { input } => match input {
                crate::Input::Backspace => {
                    session.read_buf.pop();
                }
                crate::Input::Enter => {
                    let msg: Arc<Message> = Message::Chat {
                        user: session.user.as_ref().unwrap().name.clone(),
                        body: session.read_buf.clone(),
                    }
                    .into();
                    session.read_buf.clear();

                    let txs = session.txs.clone();
                    tokio::spawn(async move {
                        for tx in txs.read().await.values() {
                            tx.try_send(Event::MessageReceived { msg: msg.clone() })
                                .expect("queue full");
                        }
                    });

                    continue; // because we've just queued a MessageReceived for ourselves
                }
                crate::Input::Char(c) => {
                    session.read_buf.push(c);
                }
            },
            Event::Resize { w, h } => {
                session.framebuffer.resize(w, h);
                session.term_size = (w, h);
            }
        }

        session.framebuffer.clear();
        let mut pane = Pane::new(&mut session.framebuffer)
            .with_title("Pane #1")
            .with_pos(1, 1)
            .with_width(session.term_size.0 - 2)
            .with_height(session.term_size.1 - 2)
            .build();
        for (y, msg) in session.message_log.iter().enumerate() {
            match &**msg {
                Message::Server { .. } => todo!(),
                Message::Chat { user, body } => {
                    pane.putstr(&format!("[{}] ", user), 0, y, Some(ORANGE), None);
                    pane.putstr(body, user.len() + 3, y, None, None);
                }
            }
        }
        pane.putstr(
            &format!("> {}", session.read_buf),
            0,
            pane.inner_height() - 1,
            None,
            None,
        );

        session
            .ssh_tx
            .as_mut()
            .unwrap()
            .data(session.framebuffer.as_ansi_escaped_vec().as_slice())
            .await
            .unwrap();
    }
}
