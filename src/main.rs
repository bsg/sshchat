use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use russh::server::{self, Msg, Server as _};
use russh::{Channel, ChannelId, Preferred};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock, mpsc};

use crate::framebuffer::Framebuffer;

mod app;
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
    term_size: (usize, usize),
    framebuffer: Framebuffer,
    read_buf: String,
    user: Option<User>,
}

impl Session {
    pub async fn send_event(&self, receiver: usize, event: Event) {
        self.txs
            .read()
            .await
            .get(&receiver)
            .unwrap()
            .send(event)
            .await
            .unwrap();
    }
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
            app::event_loop(sref).await;
        });

        Ok(true)
    }

    async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
        Ok(server::Auth::Accept)
    }

    async fn data(
        &mut self,
        _channel: ChannelId,
        data: &[u8],
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let session = self.session.get_mut();
        let input = match data {
            // Ctrl+C
            [3] => return Err(russh::Error::Disconnect),
            // Backspace | Del
            [8] | [127] => Input::Backspace,
            [b'\r'] => Input::Enter,
            data => Input::Char(str::from_utf8(data).unwrap().chars().nth(0).unwrap()),
        };

        session.send_event(self.id, Event::Input { input }).await;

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
        self.session
            .get_mut()
            .send_event(
                self.id,
                Event::Resize {
                    w: col_width as usize,
                    h: row_height as usize,
                },
            )
            .await;
        session.channel_success(channel).unwrap();
        // TODO wanna move this over to the app side?
        session.data(channel, "\x1b[?25l".into()).unwrap(); // hide cursor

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
        self.session
            .get_mut()
            .send_event(
                self.id,
                Event::Resize {
                    w: col_width as usize,
                    h: row_height as usize,
                },
            )
            .await;

        session.channel_success(channel).unwrap();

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

enum Message {
    Server { body: String },
    Chat { user: String, body: String },
}

enum Input {
    Backspace,
    Enter,
    Char(char),
}

enum Event {
    Resize { w: usize, h: usize },
    Input { input: Input },
    MessageReceived { msg: Arc<Message> },
}
