//! bug-1907: the drops of a statement's pending temporaries on a call's error exit,
//! shared between the exits of one statement.
//!
//! A failing call leaves its statement, so it frees every temporary the statement has
//! made so far. Each exit used to emit a complete drop of every one, and a statement of
//! `m` fallible calls that each leave a record temporary (`[f(k), f(k + 1), …]`) emitted
//! `m^2 / 2` drops. Now an exit with temporaries pending branches into a pad that frees
//! them and then leaves: the pad for the first `j` temporaries drops temporary `j` and
//! continues into the pad for the first `j - 1`, the way the error-return pads drop one
//! cleanup each (`builder_exits.rs:error_return_pad_label`). The chain ends in a tail
//! pad holding what follows the frees, so every exit with the same temporaries pending
//! and the same way out enters the same chain, and a statement costs one drop per
//! temporary.
//!
//! The pads carry the error-return pads' label stem (`ERROR_RETURN_PAD`): they are
//! landing pads of the same kind, and the layout rows that place cold exits before
//! the first pad, treat a branch to one as cold, and the owner-count helpers that skip
//! everything from the first pad on all find them by it.
//!
//! A temporary's drop reads only its own slot (a fresh frame slot per temporary, so the
//! slot identifies it) and the builder state in [`PathState`], so a pad is keyed by its
//! successor, the temporary and that state. A pad's code is emitted when first needed
//! and placed after the body ([`CodeBuilder::append_statement_temp_pads`]), deepest
//! first, so every branch into and between pads goes forward.

use crate::codegen::engine::builder::*;
use crate::optimizer::opt2::layout::ERROR_RETURN_PAD;
use crate::target::shared::abi;
use std::collections::HashMap;

/// The builder state a temporary's drop reads besides the temporary itself.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PathState {
    /// A `RETURN` already closed the pending resource temporaries on this path.
    resources_closed: bool,
    /// The slot of the value the exit carries out of the scope, which no drop frees.
    escaping: Option<usize>,
}

/// What an exit does after its temporaries are freed, as far as it differs between exits.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ErrorExitTail {
    /// Leave the function through the error-return pad with this label.
    ThroughPad(String),
    /// Return with the parked `Result` and nothing left to clean.
    Return(Option<usize>),
    /// Route to the function's trap handler, dropping these inner cleanups first.
    Trap(Vec<ErrorReturnPadEntry>, Option<usize>),
}

struct ChainEntry {
    slot: usize,
    shallow: bool,
    /// The pad freeing the temporaries up to and including this one, then the tail.
    label: String,
}

/// The pads resolved for the pending temporaries of the exit last emitted: entry `j`
/// is valid while the temporaries before it are the ones it was resolved for. Like
/// `CleanupStack`'s pad labels (bug-2131), so an exit resolves only the temporaries
/// pushed since the last one instead of walking the whole prefix through the maps.
struct Chain {
    tail: String,
    state: PathState,
    entries: Vec<ChainEntry>,
}

#[derive(Default)]
pub(crate) struct StatementTempPads {
    /// `(successor, temporary slot, shallow, state)` to the pad's label.
    pads: HashMap<(String, usize, bool, PathState), String>,
    tails: HashMap<ErrorExitTail, String>,
    code: Vec<ErrorReturnPad>,
    chain: Option<Chain>,
}

impl CodeBuilder<'_> {
    /// [`Self::emit_call_error_exit`] with temporaries pending: park the `Result` and
    /// branch into the shared chain that frees them (newest first, as the inline
    /// sequence did) and leaves.
    pub(crate) fn emit_call_error_exit_sharing_temps(
        &mut self,
        destination: ExitDestination,
    ) -> Result<(), String> {
        let count = self.pending_temp_frees.len();
        self.store_pending_current_result();
        let tail = self.error_exit_tail(destination)?;
        let pad = self.statement_temp_pad(count, &tail)?;
        self.emit(abi::branch(&pad));
        Ok(())
    }

    /// The label of the tail pad for an exit leaving by `destination`, emitted on first
    /// use: what [`Self::emit_call_error_exit`] does once the temporaries are freed.
    fn error_exit_tail(&mut self, destination: ExitDestination) -> Result<String, String> {
        let escaping = self.escaping_value_slot;
        let through_pad =
            matches!(destination, ExitDestination::Return) && !self.active_cleanups.is_empty();
        let key = if through_pad {
            ErrorExitTail::ThroughPad(self.error_return_pad_target()?)
        } else if matches!(destination, ExitDestination::Return) {
            ErrorExitTail::Return(escaping)
        } else {
            let cleanups = self.trap_route_cleanups();
            let entries = cleanups
                .iter()
                .map(|cleanup| self.error_return_pad_entry(cleanup))
                .collect();
            ErrorExitTail::Trap(entries, escaping)
        };
        if let Some(label) = self.statement_temp_pads.tails.get(&key) {
            return Ok(label.clone());
        }
        let label = self.label(ERROR_RETURN_PAD);
        self.statement_temp_pads
            .tails
            .insert(key.clone(), label.clone());
        let body = std::mem::take(&mut self.instructions);
        self.emit(abi::label(&label));
        let emitted = match &key {
            ErrorExitTail::ThroughPad(target) => {
                self.emit_thread_exit_mark(false);
                self.emit(abi::branch(target));
                Ok(())
            }
            _ => {
                self.load_pending_result_registers();
                self.emit_current_result_exit(destination)
            }
        };
        let code = std::mem::replace(&mut self.instructions, body);
        emitted?;
        self.statement_temp_pads.code.push(ErrorReturnPad {
            depth: 0,
            label: label.clone(),
            successor: None,
            code,
        });
        Ok(label)
    }

    /// The label of the pad that frees the first `count` pending temporaries, newest
    /// first, and continues into `tail`; creates the pads the chain is missing.
    fn statement_temp_pad(&mut self, count: usize, tail: &str) -> Result<String, String> {
        let state = PathState {
            resources_closed: self.resource_temps_closed_on_path,
            escaping: self.escaping_value_slot,
        };
        let mut chain = match self.statement_temp_pads.chain.take() {
            Some(chain) if chain.tail == tail && chain.state == state => chain,
            _ => Chain {
                tail: tail.to_string(),
                state,
                entries: Vec::new(),
            },
        };
        let valid = chain
            .entries
            .iter()
            .zip(&self.pending_temp_frees)
            .take(count)
            .take_while(|(entry, temp)| entry.slot == temp.slot && entry.shallow == temp.shallow)
            .count();
        chain.entries.truncate(valid);
        while chain.entries.len() < count {
            let index = chain.entries.len();
            let successor = chain
                .entries
                .last()
                .map_or_else(|| tail.to_string(), |entry| entry.label.clone());
            let temp = self.pending_temp_frees[index].clone();
            let key = (successor, temp.slot, temp.shallow, state);
            let label = match self.statement_temp_pads.pads.get(&key) {
                Some(label) => label.clone(),
                None => self.new_statement_temp_pad(key, index + 1, &temp)?,
            };
            chain.entries.push(ChainEntry {
                slot: temp.slot,
                shallow: temp.shallow,
                label,
            });
        }
        let label = chain.entries[count - 1].label.clone();
        self.statement_temp_pads.chain = Some(chain);
        Ok(label)
    }

    /// Emit the pad freeing `temp` and continuing into the key's successor, as the
    /// `depth`-th of its chain, into a side buffer held for placement after the body.
    fn new_statement_temp_pad(
        &mut self,
        key: (String, usize, bool, PathState),
        depth: usize,
        temp: &PendingTemp,
    ) -> Result<String, String> {
        let successor = key.0.clone();
        let label = self.label(ERROR_RETURN_PAD);
        self.statement_temp_pads.pads.insert(key, label.clone());
        let body = std::mem::take(&mut self.instructions);
        self.emit(abi::label(&label));
        let emitted = self.emit_pending_temp_free(temp);
        let code = std::mem::replace(&mut self.instructions, body);
        emitted?;
        self.statement_temp_pads.code.push(ErrorReturnPad {
            depth,
            label: label.clone(),
            successor: Some(successor),
            code,
        });
        Ok(label)
    }

    /// Append the held pads after the function body, deepest first, so a pad's
    /// successor (one shorter, or the tail) always follows it. A pad falls through into
    /// its successor when that is the next pad placed, and branches otherwise. Runs
    /// before the error-return pads, which a tail may branch to.
    pub(crate) fn append_statement_temp_pads(&mut self) {
        let mut pads = std::mem::take(&mut self.statement_temp_pads.code);
        // Stable: pads of equal depth keep their creation order (determinism).
        pads.sort_by_key(|pad| std::cmp::Reverse(pad.depth));
        let next_labels: Vec<Option<String>> = pads
            .iter()
            .skip(1)
            .map(|pad| Some(pad.label.clone()))
            .chain(std::iter::once(None))
            .collect();
        for (pad, next) in pads.into_iter().zip(next_labels) {
            self.instructions.extend(pad.code);
            if let Some(successor) = pad.successor {
                if next.as_deref() != Some(successor.as_str()) {
                    self.emit(abi::branch(&successor));
                }
            }
        }
    }
}
