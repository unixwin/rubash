use super::*;
use crate::executor::ComsubElementSlot;

#[test]
fn nested_frames_restore_on_unwind_without_replaying_marks() {
    let mut executor = Executor::new();
    let frame = |line| ComsubSiteFrame {
        generation: 1,
        slot: ComsubElementSlot::CommandWord(0),
        line,
    };
    {
        let outer = FrameScope::enter(&mut executor, frame(1));
        let exec = &*outer.executor;
        exec.comsub_site.mark.set(Some(ComsubSiteMark {
            ordinal: 0,
            line_offset: 1,
        }));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let inner = FrameScope::enter(exec, frame(2));
            assert_eq!(inner.executor.comsub_site.frame.get().unwrap().line, 2);
            assert!(exec.comsub_site.mark.take().is_some());
            panic!("abort nested expansion");
        }));
        assert!(result.is_err());
        assert_eq!(exec.comsub_site.frame.get().unwrap().line, 1);
        assert!(exec.comsub_site.mark.get().is_none());
    }
    assert!(executor.comsub_site.frame.get().is_none());
}
