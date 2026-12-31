// Appended only to job_builtins/mod.rs in the throwaway archive.
#[cfg(test)]
mod verify5538 {
    use super::{CommandNode, Executor};

    fn command(text: &str) -> CommandNode {
        let mut cmd = CommandNode::new();
        cmd.words = text.split_whitespace().map(String::from).collect();
        cmd
    }

    #[test]
    fn count_calls_and_check_idle_marks() {
        for text in [
            "jobs",
            "jobs -lr",
            "jobs -p",
            "jobs -l",
            "jobs -r",
            "jobs -s",
            "jobs -n",
            "jobs -ln -pr -s",
            "jobs --",
            "jobs -x :",
        ] {
            let mut ex = Executor::new();
            let cmd = command(text);
            assert_eq!(ex.execute_jobs(&cmd).unwrap(), 0);
            ex.execute_generation.set(41);
            ex.reader_command_line.set(Some(7));
            ex.foreground_wait_count.set(13);
            ex.disposal_wait_count.set(17);
            ex.pipe_read_saw_eof.set(true);
            let before = crate::alloc_stats();
            for _ in 0..2000 {
                assert_eq!(ex.execute_jobs(&cmd).unwrap(), 0);
            }
            let after = crate::alloc_stats();
            println!(
                "{text} | alloc={} realloc={} bytes={}",
                after.alloc_count - before.alloc_count,
                after.realloc_count - before.realloc_count,
                after.alloc_bytes - before.alloc_bytes
            );
            assert_eq!(ex.reap_prev_mark.get(), (41, Some(7), 13));
            assert_eq!(ex.disposal_prev_mark.get(), 17);
            assert!(!ex.pipe_read_saw_eof.get());
        }
    }

    #[test]
    fn signal_with_no_job_row() {
        for (text, remaining) in [
            ("jobs", 0),
            ("jobs -p", 0),
            ("jobs -n", 0),
            ("jobs -r", 1),
            ("jobs -s", 1),
        ] {
            let mut ex = Executor::new();
            // Queue a synthetic, silent background SIGTERM. No OS signal is sent.
            ex.note_child_signal_death(12345, 15, "sample".into(), false);
            assert_eq!(ex.pending_signal_notices.borrow().len(), 1);
            assert!(ex.shell_state.job_table.jobs.is_empty());
            assert_eq!(ex.execute_jobs(&command(text)).unwrap(), 0);
            let count = ex.pending_signal_notices.borrow().len();
            println!("{text} | pending=1 -> {count}");
            assert_eq!(count, remaining);
        }
    }
}
