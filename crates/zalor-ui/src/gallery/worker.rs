//! One thread that makes the gallery's lists, so that a long one holds no frame up. A newer job
//! takes the place of one not started yet, and old lists are freed there too.
//!
//! The web has no threads, and tests must not depend on their timing: there a job runs when it
//! is sent and its result is picked up later, as from the thread.

/// Work whose result is a `T`.
pub(crate) type Job<T> = Box<dyn FnOnce() -> T + Send>;

#[cfg(not(any(test, target_arch = "wasm32")))]
mod imp {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::Job;

    enum Task<T> {
        Run(Job<T>),
        /// Freed there.
        Free(T),
    }

    pub(crate) struct Worker<T> {
        tasks: Option<Sender<Task<T>>>,
        results: Option<Receiver<T>>,
        /// Done here when no thread could be started.
        done: Option<T>,
    }

    impl<T> Default for Worker<T> {
        fn default() -> Self {
            Self {
                tasks: None,
                results: None,
                done: None,
            }
        }
    }

    impl<T: Send + 'static> Worker<T> {
        fn start(&mut self) {
            let (tasks, incoming) = channel::<Task<T>>();
            let (outgoing, results) = channel();
            let spawned = std::thread::Builder::new()
                .name("zalor-gallery".into())
                .spawn(move || {
                    while let Ok(mut task) = incoming.recv() {
                        let mut run = None;
                        loop {
                            match task {
                                Task::Run(job) => run = Some(job),
                                Task::Free(old) => drop(old),
                            }
                            let Ok(next) = incoming.try_recv() else { break };
                            task = next;
                        }
                        if let Some(job) = run
                            && outgoing.send(job()).is_err()
                        {
                            break;
                        }
                    }
                });
            if spawned.is_ok() {
                self.tasks = Some(tasks);
                self.results = Some(results);
            }
        }

        pub(crate) fn send(&mut self, job: Job<T>) {
            if self.tasks.is_none() {
                self.start();
            }
            match &self.tasks {
                Some(tasks) => drop(tasks.send(Task::Run(job))),
                None => self.done = Some(job()),
            }
        }

        pub(crate) fn poll(&mut self) -> Option<T> {
            self.done
                .take()
                .or_else(|| self.results.as_ref()?.try_recv().ok())
        }

        pub(crate) fn free(&self, old: T) {
            if let Some(tasks) = &self.tasks {
                drop(tasks.send(Task::Free(old)));
            }
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
mod imp {
    use super::Job;

    pub(crate) struct Worker<T> {
        job: Option<Job<T>>,
        /// Keeps the result back, as a slow thread would.
        #[cfg(test)]
        pub(crate) held: bool,
        /// How many jobs it was given.
        #[cfg(test)]
        pub(crate) sent: usize,
    }

    impl<T> Default for Worker<T> {
        fn default() -> Self {
            Self {
                job: None,
                #[cfg(test)]
                held: false,
                #[cfg(test)]
                sent: 0,
            }
        }
    }

    impl<T> Worker<T> {
        pub(crate) fn send(&mut self, job: Job<T>) {
            #[cfg(test)]
            {
                self.sent += 1;
            }
            self.job = Some(job);
        }

        pub(crate) fn poll(&mut self) -> Option<T> {
            #[cfg(test)]
            if self.held {
                return None;
            }
            self.job.take().map(|job| job())
        }

        #[expect(clippy::unused_self, reason = "as the thread's")]
        pub(crate) fn free(&self, old: T) {
            drop(old);
        }
    }
}

pub(crate) use imp::Worker;
