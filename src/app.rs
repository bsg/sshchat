use std::sync::Arc;

use crate::{Event, Message, Session};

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

        session.framebuffer.putstr(
            &format!("> {}", session.read_buf),
            0,
            session.term_size.1 - 1,
            None,
            None,
        );

        session
            .ssh_tx
            .as_mut()
            .unwrap()
            .data(session.framebuffer.as_vec().as_slice())
            .await
            .unwrap();
    }
}
