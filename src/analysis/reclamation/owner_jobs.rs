// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Each root is solved from an independent copy of the registered graph.
//! Consume solutions in declaration-key order: the first diagnostic wins.
use std::{sync::mpsc, thread};

pub(crate) fn for_each_ordered<T: Send>(
    owners: &[String],
    solve: impl Fn(&str) -> T + Sync,
    mut absorb: impl FnMut(&str, T),
) {
    // Limit simultaneously live graphs on high-core-count hosts. Small
    // modules and diagnostic traces use the original sequential order.
    let workers = thread::available_parallelism().map_or(1, |n| n.get()).min(4);
    if workers == 1 || owners.len() < workers * 8
        || std::env::var_os("BRIEV_DIAG_RECLAMATION").is_some()
        || std::env::var_os("BRIEV_DRIFT_DIR").is_some()
    {
        for owner in owners {
            absorb(owner, solve(owner));
        }
        return;
    }
    thread::scope(|scope| {
        let mut results = Vec::with_capacity(workers);
        for lane in 0..workers {
            let (send, receive) = mpsc::sync_channel(0);
            let solve = &solve;
            scope.spawn(move || {
                for owner in owners.iter().skip(lane).step_by(workers) {
                    if send.send(solve(owner)).is_err() {
                        return;
                    }
                }
            });
            results.push(receive);
        }
        for (i, owner) in owners.iter().enumerate() {
            absorb(owner, results[i % workers].recv().expect("owner worker stopped"));
        }
    });
}
