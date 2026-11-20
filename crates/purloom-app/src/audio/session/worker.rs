use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use super::tables::{TableDone, TableFn, TableJob};
use super::{Built, CompileFn};

pub(super) struct Request {
    pub(super) version: u64,
    pub(super) rate: u32,
}

pub(super) struct Outcome {
    pub(super) version: u64,
    pub(super) rate: u32,
    pub(super) built: Result<Built, String>,
}

pub(super) enum Job {
    Plan(Request),
    Tables(TableJob),
}

pub(super) enum Done {
    Plan(Outcome),
    Tables(TableDone),
}

pub(super) struct Worker {
    pub(super) requests: Option<Sender<Job>>,
    pub(super) results: Receiver<Done>,
    pub(super) handle: Option<JoinHandle<()>>,
}

fn compiled(compile: &mut CompileFn, request: &Request) -> Outcome {
    let built = catch_unwind(AssertUnwindSafe(|| compile(request.rate)))
        .unwrap_or_else(|_| Err("the compile step panicked".to_owned()));
    Outcome {
        version: request.version,
        rate: request.rate,
        built,
    }
}

fn tabled(build: Option<&mut TableFn>, job: TableJob) -> TableDone {
    let (generation, rate) = (job.generation, job.rate);
    let swaps =
        build.and_then(|build| catch_unwind(AssertUnwindSafe(|| build(job))).ok().flatten());
    TableDone {
        generation,
        rate,
        swaps,
    }
}

pub(super) fn spawn_worker(
    mut compile: CompileFn,
    mut tables: Option<TableFn>,
) -> std::io::Result<Worker> {
    let (request_sender, requests) = mpsc::channel::<Job>();
    let (result_sender, results) = mpsc::channel::<Done>();
    let handle = thread::Builder::new()
        .name("purloom-compile".to_owned())
        .spawn(move || {
            let mut queue = VecDeque::new();
            loop {
                if queue.is_empty() {
                    match requests.recv() {
                        Ok(job) => queue.push_back(job),
                        Err(_) => break,
                    }
                }
                queue.extend(requests.try_iter());
                let done = match queue.pop_front() {
                    Some(Job::Plan(_)) if queue.iter().any(|job| matches!(job, Job::Plan(_))) => {
                        continue
                    }
                    Some(Job::Plan(request)) => Done::Plan(compiled(&mut compile, &request)),
                    Some(Job::Tables(job)) => Done::Tables(tabled(tables.as_mut(), job)),
                    None => continue,
                };
                if result_sender.send(done).is_err() {
                    break;
                }
            }
        })?;
    Ok(Worker {
        requests: Some(request_sender),
        results,
        handle: Some(handle),
    })
}
