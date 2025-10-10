use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use russh::server::{self, Msg, Server as _, Session};
use russh::{Channel, ChannelId, Preferred};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::framebuffer::Framebuffer;

mod framebuffer;

#[tokio::main]
async fn main() {
    env_logger::builder()
        .filter_level(log::LevelFilter::Error)
        .init();

    let config = russh::server::Config {
        inactivity_timeout: Some(Duration::from_hours(1)),
        auth_rejection_time: std::time::Duration::from_secs(3),
        auth_rejection_time_initial: Some(std::time::Duration::from_secs(0)),
        keys: vec![
            russh::keys::PrivateKey::from_openssh(include_bytes!("../keys/id_ed25519")).unwrap(),
        ],
        preferred: Preferred {
            ..Preferred::default()
        },
        ..Default::default()
    };
    let config = Arc::new(config);
    let mut sh = Server {
        clients: Arc::new(Mutex::new(HashMap::new())),
        message_logs: Arc::new(Mutex::new(HashMap::new())),
        id: 0,
        term_size: (0, 0),
        framebuffer: Framebuffer::new(0, 0),
        read_buf: String::new(),
        user: None,
    };

    let socket = TcpListener::bind(("0.0.0.0", 2222)).await.unwrap();
    let server = sh.run_on_socket(config, &socket);

    server.await.unwrap()
}

struct User {
    name: String,
}

struct Server {
    clients: Arc<Mutex<HashMap<usize, (ChannelId, russh::server::Handle)>>>,
    message_logs: Arc<Mutex<HashMap<usize, Vec<Message>>>>,
    id: usize,
    term_size: (u32, u32),
    framebuffer: Framebuffer,
    read_buf: String,
    user: Option<User>,
}

impl server::Server for Server {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        let s = Self {
            clients: self.clients.clone(),
            message_logs: self.message_logs.clone(),
            id: self.id,
            term_size: (0, 0),
            framebuffer: Framebuffer::new(0, 0),
            read_buf: String::new(),
            user: Some(User {
                name: format!("user_{}", self.id),
            }),
        };
        self.id += 1;
        s
    }
    fn handle_session_error(&mut self, _error: <Self::Handler as russh::server::Handler>::Error) {
        eprintln!("Session error: {:#?}", _error);
    }
}

impl server::Handler for Server {
    type Error = russh::Error;

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        {
            let mut clients = self.clients.lock().await;
            clients.insert(self.id, (channel.id(), session.handle()));
            let mut message_logs = self.message_logs.lock().await;
            message_logs.insert(self.id, Vec::new());
        }
        Ok(true)
    }

    async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
        Ok(server::Auth::Accept)
    }

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        if user == "crud" && password == "123" {
            Ok(server::Auth::Accept)
        } else {
            Ok(server::Auth::reject())
        }
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match data {
            // Ctrl+C
            [3] => return Err(russh::Error::Disconnect),
            // Backspace | Del
            [8] | [127] => {
                self.read_buf.pop();
            }
            [b'\r'] => {
                for log in self.message_logs.lock().await.values_mut() {
                    log.push(Message::Chat {
                        user: self.user.as_ref().unwrap().name.clone(),
                        body: self.read_buf.clone(),
                    });
                }
                self.read_buf.clear();
            }
            data => {
                if data[0] >= b' ' {
                    self.read_buf.push_str(str::from_utf8(data).unwrap());
                }
            }
        }

        self.render(channel, session).await;

        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.framebuffer
            .resize(col_width as usize, row_height as usize);
        self.term_size = (col_width, row_height);
        session.channel_success(channel).unwrap();
        session.data(channel, "\x1b[?25l".into()).unwrap(); // hide cursor
        self.render(channel, session).await;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.framebuffer
            .resize(col_width as usize, row_height as usize);
        self.term_size = (col_width, row_height);
        session.channel_success(channel).unwrap();
        self.render(channel, session).await;
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let id = self.id;
        let clients = self.clients.clone();
        tokio::spawn(async move {
            let mut clients = clients.lock().await;
            clients.remove(&id);
        });
    }
}

impl Server {
    async fn render(&mut self, channel: ChannelId, session: &mut Session) {
        self.framebuffer.clear();

        for (y, msg) in self
            .message_logs
            .lock()
            .await
            .get(&self.id)
            .unwrap()
            .iter()
            .enumerate()
        {
            match msg {
                Message::Server { body } => todo!(),
                Message::Chat { user, body } => {
                    self.framebuffer
                        .putstr(&format!("[{}] ", user), 0, y, Some(202), None);
                    self.framebuffer.putstr(body, user.len() + 3, y, None, None);
                }
            }
        }

        self.framebuffer.putstr(
            &format!("> {}", self.read_buf),
            0,
            self.term_size.1 as usize - 1,
            None,
            None,
        );

        session
            .data(channel, self.framebuffer.as_vec().into())
            .unwrap();
    }
}

#[derive(Clone)]
enum Message {
    Server { body: String },
    Chat { user: String, body: String },
}
