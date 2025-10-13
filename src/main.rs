use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use russh::server::{self, Msg, Server as _};
use russh::{Channel, ChannelId, Preferred};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock, mpsc};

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
        id: 0,
        clients: Arc::new(Mutex::new(HashMap::new())),
        session: Arc::new(NoLock::new(Session {
            ssh_ch: None,
            rx: None,
            txs: RwLock::new(HashMap::new()).into(),
            message_log: Vec::new(),
            term_size: (0, 0),
            framebuffer: Framebuffer::new(0, 0),
            read_buf: String::new(),
            user: None,
        })),
    };

    let socket = TcpListener::bind(("0.0.0.0", 2222)).await.unwrap();
    let server = sh.run_on_socket(config, &socket);

    server.await.unwrap()
}

struct NoLock<T> {
    c: UnsafeCell<T>,
}

unsafe impl<T> Send for NoLock<T> {}
unsafe impl<T> Sync for NoLock<T> {}

impl<T> NoLock<T> {
    pub fn new(v: T) -> Self {
        NoLock { c: v.into() }
    }

    pub fn get(&self) -> &T {
        unsafe { &*self.c.get() }
    }

    #[allow(clippy::mut_from_ref)]
    pub fn get_mut(&self) -> &mut T {
        unsafe { &mut *self.c.get() }
    }
}

struct User {
    name: String,
}

struct Session {
    ssh_ch: Option<Channel<Msg>>,
    rx: Option<mpsc::Receiver<Event>>,
    txs: Arc<RwLock<HashMap<usize, mpsc::Sender<Event>>>>,
    message_log: Vec<Arc<Message>>,
    term_size: (u32, u32),
    framebuffer: Framebuffer,
    read_buf: String,
    user: Option<User>,
}

struct Server {
    id: usize,
    clients: Arc<Mutex<HashMap<usize, (ChannelId, russh::server::Handle)>>>,
    session: Arc<NoLock<Session>>,
}

impl server::Server for Server {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        let s = Self {
            id: self.id,
            clients: self.clients.clone(),
            session: Arc::new(NoLock::new(Session {
                ssh_ch: None,
                rx: None,
                txs: self.session.get().txs.clone(),
                message_log: Vec::new(),
                term_size: (0, 0),
                framebuffer: Framebuffer::new(0, 0),
                read_buf: String::new(),
                user: Some(User {
                    name: format!("user_{}", self.id),
                }),
            })),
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
        session: &mut server::Session,
    ) -> Result<bool, Self::Error> {
        let mut clients = self.clients.lock().await;
        let s = self.session.get_mut();
        clients.insert(self.id, (channel.id(), session.handle()));

        let (tx, rx) = mpsc::channel(1024);
        s.rx = Some(rx);
        s.txs.write().await.insert(self.id, tx);
        s.ssh_ch = Some(channel);

        let sref = self.session.clone();
        tokio::spawn(async {
            event_loop(sref).await;
        });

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
        _channel: ChannelId,
        data: &[u8],
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let s = self.session.get_mut();
        match data {
            // Ctrl+C
            [3] => return Err(russh::Error::Disconnect),
            // Backspace | Del
            [8] | [127] => {
                s.read_buf.pop();
            }
            [b'\r'] => {
                let msg = Message::Chat {
                    user: s.user.as_ref().unwrap().name.clone(),
                    body: s.read_buf.clone(),
                };
                s.read_buf.clear();

                for tx in s.txs.read().await.values() {
                    let _ = tx
                        .send(Event::MessageReceived {
                            msg: msg.clone().into(),
                        })
                        .await;
                }
            }
            data => {
                if data[0] >= b' ' {
                    s.read_buf.push_str(str::from_utf8(data).unwrap());
                }
            }
        }

        s.txs
            .read()
            .await
            .get(&self.id)
            .unwrap()
            .send(Event::Refresh)
            .await
            .unwrap();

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
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let s = self.session.get_mut();
        s.framebuffer
            .resize(col_width as usize, row_height as usize);
        s.term_size = (col_width, row_height);
        session.channel_success(channel).unwrap();
        session.data(channel, "\x1b[?25l".into()).unwrap(); // hide cursor

        s.txs
            .read()
            .await
            .get(&self.id)
            .unwrap()
            .send(Event::Refresh)
            .await
            .unwrap();

        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let s = self.session.get_mut();
        s.framebuffer
            .resize(col_width as usize, row_height as usize);
        s.term_size = (col_width, row_height);
        session.channel_success(channel).unwrap();

        s.txs
            .read()
            .await
            .get(&self.id)
            .unwrap()
            .send(Event::Refresh)
            .await
            .unwrap();

        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let id = self.id;
        let clients = self.clients.clone();
        let session = self.session.clone();
        tokio::spawn(async move {
            let mut clients = clients.lock().await;
            clients.remove(&id);

            let mut txs = session.get().txs.write().await;
            txs.remove(&id);
        });
    }
}

async fn event_loop(session: Arc<NoLock<Session>>) {
    let s = session.get_mut();

    while let Some(event) = s.rx.as_mut().unwrap().recv().await {
        let mut should_render = false;
        match event {
            Event::MessageReceived { msg } => {
                s.message_log.push(msg);
                should_render = true;
            }
            Event::Refresh => should_render = true,
            Event::Input => todo!(),
        }

        if should_render {
            s.framebuffer.clear();
            for (y, msg) in s.message_log.iter().enumerate() {
                match &**msg {
                    Message::Server { .. } => todo!(),
                    Message::Chat { user, body } => {
                        s.framebuffer
                            .putstr(&format!("[{}] ", user), 0, y, Some(202), None);
                        s.framebuffer.putstr(body, user.len() + 3, y, None, None);
                    }
                }
            }

            let read_buf = s.read_buf.clone();
            let term_size = s.term_size;
            s.framebuffer.putstr(
                &format!("> {}", read_buf),
                0,
                term_size.1 as usize - 1,
                None,
                None,
            );

            s.ssh_ch
                .as_mut()
                .unwrap()
                .data(s.framebuffer.as_vec().as_slice())
                .await
                .unwrap();
        }
    }
}

#[derive(Clone)]
enum Message {
    Server { body: String },
    Chat { user: String, body: String },
}

#[derive(Clone)]
enum Event {
    Refresh, // FIXME this is temporary, need more specific event kinds for where this is used
    Input,
    MessageReceived { msg: Arc<Message> },
}
