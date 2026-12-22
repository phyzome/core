//! Layers synthesized ahead of the thread that asks for them. That thread
//! still asks one by one, in the order it always did, and keeps every rule of
//! the stem cache: here the samples are only made sooner. A layer depends on
//! nothing but itself, so who makes it, and when, cannot be heard.
use super::{Layer, Project, Stereo, effects::Meters, silent};
use std::sync::{Condvar, Mutex, MutexGuard};

/// More helpers gain little: the longest layer and the sum are waited for.
const MOST: usize = 4;
/// What the layers made ahead may hold together.
const MEMORY: usize = 512 << 20;

/// How many helpers a print of this length gets. One layer takes its samples
/// and, while it is made, a curve of half that size.
pub(super) fn helpers(frames: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let layer = frames * (size_of::<Stereo>() + size_of::<f32>());
    MOST.min(cores).min(MEMORY / layer.max(1))
}

/// Every layer whose own audio `ducked` asks for, in the order it asks.
pub(super) fn requests<'a>(project: &'a Project, layer: &'a Layer, beat: f64) -> Vec<&'a Layer> {
    let mut asked = vec![];
    if layer.voice != "group" {
        asked.push(layer);
    } else if !silent(layer, beat) {
        for inside in &project.layers {
            if inside.group.as_ref() == Some(&layer.id) {
                asked.extend(requests(project, inside, beat));
            }
        }
    }
    if let Some(d) = &layer.duck
        && d.length_ms.is_none()
    {
        for id in d.triggers() {
            asked.extend(project.layers.iter().find(|l| l.id == *id));
        }
    }
    asked
}

type Audio = (Vec<Stereo>, Meters);

enum State {
    Waiting,
    Making,
    Made(Audio),
    /// Handed over, or left to the thread that asks.
    Gone,
}

struct Desk {
    layers: Vec<(String, State)>,
    /// Layers being made, or made and not yet asked for.
    held: usize,
    stop: bool,
}

pub(super) struct Ahead {
    desk: Mutex<Desk>,
    moved: Condvar,
    most: usize,
}

impl Ahead {
    /// For these layers, holding at most `most` of them at a time.
    pub(super) fn new(layers: &[&Layer], most: usize) -> Self {
        let waiting = |l: &&Layer| (l.id.clone(), State::Waiting);
        Self {
            desk: Mutex::new(Desk {
                layers: layers.iter().map(waiting).collect(),
                held: 0,
                stop: false,
            }),
            moved: Condvar::new(),
            most,
        }
    }

    // Nothing panics while it holds the lock.
    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap()
    }

    /// The audio of this layer, waiting for it if it is being made. None when
    /// no helper has begun it, or one failed: then the caller makes it itself,
    /// so nobody ever waits for a layer that nobody makes.
    pub(super) fn take(&self, id: &str) -> Option<Audio> {
        let mut desk = self.desk();
        let next = |(name, state): &(String, State)| name == id && !matches!(state, State::Gone);
        let at = desk.layers.iter().position(next)?;
        while matches!(desk.layers[at].1, State::Making) {
            desk = self.moved.wait(desk).unwrap();
        }
        let State::Made(audio) = std::mem::replace(&mut desk.layers[at].1, State::Gone) else {
            return None;
        };
        desk.held -= 1;
        self.moved.notify_all();
        Some(audio)
    }

    /// One helper: makes the layers given to `new`, first to last, until none
    /// is left.
    pub(super) fn help(&self, layers: &[&Layer], make: impl Fn(&Layer) -> Audio) {
        loop {
            let mut desk = self.desk();
            let at = loop {
                let waiting = |(_, state): &(String, State)| matches!(state, State::Waiting);
                let next = desk.layers.iter().position(waiting);
                match next {
                    Some(at) if !desk.stop && desk.held < self.most => break at,
                    Some(_) if !desk.stop => desk = self.moved.wait(desk).unwrap(),
                    _ => return,
                }
            };
            desk.layers[at].1 = State::Making;
            desk.held += 1;
            drop(desk);
            let mut making = Making {
                ahead: self,
                at,
                audio: None,
            };
            making.audio = Some(make(layers[at]));
        }
    }

    /// Helpers begin no further layer.
    pub(super) fn stop(&self) {
        self.desk().stop = true;
        self.moved.notify_all();
    }
}

/// Stops the helpers when dropped, also on an error.
pub(super) struct Stop<'a>(pub(super) &'a Ahead);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Puts the layer down when it is made, or gives it up if `make` panics.
struct Making<'a> {
    ahead: &'a Ahead,
    at: usize,
    audio: Option<Audio>,
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        let mut desk = self.ahead.desk();
        desk.layers[self.at].1 = match self.audio.take() {
            Some(audio) => State::Made(audio),
            None => {
                desk.held -= 1;
                State::Gone
            }
        };
        self.ahead.moved.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn audio(value: f32) -> Audio {
        (vec![[value; 2]], Meters::default())
    }

    #[test]
    fn never_holds_more_than_it_may_and_gives_each_layer_once() {
        let project = crate::testing::ensemble();
        let layers: Vec<&Layer> = project.layers.iter().chain(&project.layers).collect();
        let ahead = Ahead::new(&layers, 2);
        let made = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    ahead.help(&layers, |l| {
                        made.fetch_add(1, Ordering::Relaxed);
                        assert!(ahead.desk().held <= 2);
                        audio(l.id.len() as f32)
                    })
                });
            }
            let mut own = 0;
            for layer in &layers {
                match ahead.take(&layer.id) {
                    Some((samples, _)) => assert_eq!(samples, [[layer.id.len() as f32; 2]]),
                    None => own += 1,
                }
            }
            assert!(ahead.take(&layers[0].id).is_none());
            assert_eq!(own + made.load(Ordering::Relaxed), layers.len());
        });
    }

    #[test]
    fn a_failed_helper_leaves_its_layer_to_the_asker() {
        let project = crate::testing::ensemble();
        let layers: Vec<&Layer> = project.layers.iter().collect();
        let ahead = Ahead::new(&layers, 1);
        let began = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let helper = scope.spawn(|| {
                ahead.help(&layers, |_| {
                    began.wait();
                    panic!("a layer that cannot be made")
                })
            });
            began.wait();
            assert!(ahead.take(&layers[0].id).is_none());
            assert!(helper.join().is_err());
        });
        assert_eq!(ahead.desk().held, 0);
    }

    #[test]
    fn a_stopped_helper_begins_nothing_more() {
        let project = crate::testing::ensemble();
        let layers: Vec<&Layer> = project.layers.iter().collect();
        let ahead = Ahead::new(&layers, layers.len());
        ahead.help(&layers, |_| {
            ahead.stop();
            audio(0.)
        });
        assert!(ahead.take(&layers[0].id).is_some());
        assert!(ahead.take(&layers[1].id).is_none());
    }

    #[test]
    fn a_long_print_gets_fewer_helpers() {
        let minutes = |n: usize| helpers((60 * n + 4) * super::super::RATE);
        assert!(minutes(1) >= 1 && minutes(1) <= MOST);
        assert!(minutes(6) <= 2);
        assert_eq!(minutes(20), 0);
    }
}
