use pi_freefall::pi::{Mode, PiClient, PiEvent};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};

pub(super) enum Command {
    Prompt(String),
    Confirm(String, bool),
    Stop,
    Restart(Mode, Sender<PiEvent>),
}

pub(super) struct Session {
    commands: Option<Sender<Command>>,
    pub events: Receiver<PiEvent>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(mode: Mode) -> Self {
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let worker = thread::spawn(move || run_client(mode, rx, tx));
        Self {
            commands: Some(commands),
            events,
            worker: Some(worker),
        }
    }

    pub fn send(&self, command: Command) -> bool {
        self.commands
            .as_ref()
            .is_some_and(|commands| commands.send(command).is_ok())
    }

    pub fn stop(&mut self) {
        // Dropping the receiver discards queued events before stopping.
        let (_, events) = mpsc::channel();
        self.events = events;
        let _ = self.send(Command::Stop);
    }

    pub fn restart(&mut self, mode: Mode) -> bool {
        // Dropping the receiver also discards callbacks queued before restart.
        let (tx, events) = mpsc::channel();
        self.events = events;
        self.send(Command::Restart(mode, tx))
    }

    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.commands.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run_client(initial_mode: Mode, commands: Receiver<Command>, mut events: Sender<PiEvent>) {
    let mut mode = initial_mode;
    loop {
        let callback = events.clone();
        let mut client = match PiClient::start(mode, move |event| {
            let _ = callback.send(event);
        }) {
            Ok(client) => Some(client),
            Err(error) => {
                let _ = events.send(PiEvent::Error(error.to_string()));
                None
            }
        };
        loop {
            let result = match commands.recv() {
                Err(_) => return,
                Ok(Command::Stop) => {
                    client = None;
                    continue;
                }
                Ok(Command::Restart(next_mode, next_events)) => {
                    drop(client);
                    mode = next_mode;
                    events = next_events;
                    break;
                }
                Ok(Command::Prompt(text)) => match &client {
                    Some(client) => client.prompt(&text),
                    None => continue,
                },
                Ok(Command::Confirm(id, allow)) => match &client {
                    Some(client) => client.confirm(&id, allow),
                    None => continue,
                },
            };
            if let Err(error) = result {
                let _ = events.send(PiEvent::Error(error.to_string()));
            }
        }
    }
}
