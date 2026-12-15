use pi_freefall::pi::{PiClient, PiEvent};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};

pub(super) enum Command {
    Prompt(String),
    Confirm(String, bool),
    Restart(Sender<PiEvent>),
}

pub(super) struct Session {
    commands: Sender<Command>,
    pub events: Receiver<PiEvent>,
    worker: JoinHandle<()>,
}

impl Session {
    pub fn start() -> Self {
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let worker = thread::spawn(move || run_client(rx, tx));
        Self {
            commands,
            events,
            worker,
        }
    }

    pub fn send(&self, command: Command) -> bool {
        self.commands.send(command).is_ok()
    }

    pub fn restart(&mut self) -> bool {
        // Dropping the receiver also discards callbacks queued before abort.
        let (tx, events) = mpsc::channel();
        self.events = events;
        self.send(Command::Restart(tx))
    }

    pub fn shutdown(self) {
        drop(self.commands);
        drop(self.events);
        let _ = self.worker.join();
    }
}

fn run_client(commands: Receiver<Command>, mut events: Sender<PiEvent>) {
    loop {
        let callback = events.clone();
        let client = match PiClient::start(move |event| {
            let _ = callback.send(event);
        }) {
            Ok(client) => Some(client),
            Err(error) => {
                let _ = events.send(PiEvent::Error(error.to_string()));
                None
            }
        };
        loop {
            let result = match (commands.recv(), &client) {
                (Err(_), _) => {
                    if let Some(client) = client {
                        let _ = client.abort();
                    }
                    return;
                }
                (Ok(Command::Restart(next)), _) => {
                    if let Some(client) = client {
                        let _ = client.abort();
                    }
                    events = next;
                    break;
                }
                (Ok(Command::Prompt(text)), Some(client)) => client.prompt(&text),
                (Ok(Command::Confirm(id, allow)), Some(client)) => client.confirm(&id, allow),
                (_, None) => continue,
            };
            if let Err(error) = result {
                let _ = events.send(PiEvent::Error(error.to_string()));
            }
        }
    }
}
