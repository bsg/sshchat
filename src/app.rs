use std::sync::Arc;

use crate::{Event, Message, NoLock, Session};

pub async fn event_loop(session: Arc<NoLock<Session>>) {
    let session = session.get_mut();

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

                    for tx in session.txs.read().await.values() {
                        let _ = tx.send(Event::MessageReceived { msg: msg.clone() }).await;
                    }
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
        for (y, msg) in session.message_log.iter().enumerate() {
            match &**msg {
                Message::Server { .. } => todo!(),
                Message::Chat { user, body } => {
                    session
                        .framebuffer
                        .putstr(&format!("[{}] ", user), 0, y, Some(202), None);
                    session
                        .framebuffer
                        .putstr(body, user.len() + 3, y, None, None);
                }
            }
        }

        let read_buf = session.read_buf.clone();
        let term_size = session.term_size;
        session
            .framebuffer
            .putstr(&format!("> {}", read_buf), 0, term_size.1 - 1, None, None);

        session
            .ssh_ch
            .as_mut()
            .unwrap()
            .data(session.framebuffer.as_vec().as_slice())
            .await
            .unwrap();
    }
}
