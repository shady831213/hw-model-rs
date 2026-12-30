//! Custody and close transitions for one point-to-point connection.
use super::LinkError;
use crate::StepOutcome;
use std::{collections::VecDeque, mem};

pub(super) enum ReceiverState<T> {
    Closed,
    Rendezvous(Post<T>),
    Fifo { queue: VecDeque<T>, capacity: usize },
}

pub(super) enum Post<T> {
    Idle,
    Pending,
    Delivered(T),
}

pub(super) struct Wire<T> {
    receiver: ReceiverState<T>,
    sender_open: bool,
}

impl<T> Wire<T> {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            receiver: if capacity == 0 {
                ReceiverState::Rendezvous(Post::Idle)
            } else {
                ReceiverState::Fifo {
                    queue: VecDeque::with_capacity(capacity),
                    capacity,
                }
            },
            sender_open: true,
        }
    }

    pub(super) const fn close_sender(&mut self) {
        self.sender_open = false;
    }

    /// Return owned payloads to the caller for destruction outside the lock.
    pub(super) const fn close_receiver(&mut self) -> ReceiverState<T> {
        mem::replace(&mut self.receiver, ReceiverState::Closed)
    }

    pub(super) const fn receiver_posted(&self) -> Result<bool, LinkError> {
        match self.receiver {
            ReceiverState::Closed => Err(LinkError::Disconnected),
            ReceiverState::Rendezvous(Post::Pending) => Ok(true),
            _ => Ok(false),
        }
    }

    pub(super) fn send(&mut self, offer: &mut Option<T>) -> StepOutcome<(), LinkError> {
        use StepOutcome::{Complete, InProgress};
        match &mut self.receiver {
            ReceiverState::Closed if offer.is_some() => {
                return Complete(Err(LinkError::Disconnected));
            }
            ReceiverState::Rendezvous(post @ Post::Pending) if let Some(word) = offer.take() => {
                *post = Post::Delivered(word);
            }
            ReceiverState::Fifo { queue, capacity }
                if queue.len() < *capacity
                    && let Some(word) = offer.take() =>
            {
                queue.push_back(word);
            }
            _ => return InProgress,
        }
        Complete(Ok(()))
    }

    pub(super) fn receive(&mut self, request: &mut Option<()>) -> StepOutcome<T, LinkError> {
        use StepOutcome::{Complete, InProgress};
        match &mut self.receiver {
            ReceiverState::Closed => Complete(Err(LinkError::Disconnected)),
            ReceiverState::Rendezvous(post) => match mem::replace(post, Post::Idle) {
                Post::Delivered(word) => Complete(Ok(word)),
                Post::Idle if request.is_none() => InProgress,
                _ if !self.sender_open => Complete(Err(LinkError::Disconnected)),
                previous => {
                    if matches!(previous, Post::Idle) {
                        request.take();
                    }
                    *post = Post::Pending;
                    InProgress
                }
            },
            ReceiverState::Fifo { queue, .. } => {
                if request.is_none() {
                    InProgress
                } else if let Some(value) = queue.pop_front() {
                    request.take();
                    Complete(Ok(value))
                } else if !self.sender_open {
                    Complete(Err(LinkError::Disconnected))
                } else {
                    InProgress
                }
            }
        }
    }
}
