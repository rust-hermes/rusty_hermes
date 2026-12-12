use libhermes_sys::*;

struct State {
    rt: *mut HermesRt,
    // Result of running the task from inside the schedule callback.
    run_result: Option<bool>,
}

unsafe extern "C" fn run_inside_schedule(task: *mut HermesTask, user_data: *mut std::ffi::c_void) {
    unsafe {
        let state = &mut *(user_data as *mut State);
        let ok = hermes__Task__Run(state.rt, task);
        if !ok {
            // Drain the pending error the rejection left behind.
            let msg = hermes__Runtime__GetAndClearErrorMessage(state.rt, std::ptr::null_mut());
            assert!(!msg.is_null());
            hermes__Free(msg.cast());
        }
        state.run_result = Some(ok);
        hermes__Task__Delete(task);
    }
}

fn idle_gc_config() -> HermesRuntimeConfig {
    let mut cfg = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
    unsafe { hermes__RuntimeConfig__Default(cfg.as_mut_ptr()) };
    let mut cfg = unsafe { cfg.assume_init() };
    cfg.idle_time_gc = true;
    cfg
}

#[test]
fn task_cannot_run_inside_schedule_callback() {
    unsafe {
        let rt = hermes__Runtime__NewWithConfig(&idle_gc_config());
        assert!(!rt.is_null());
        let mut state = State {
            rt,
            run_result: None,
        };
        assert!(hermes__Runtime__SetEventLoopControl(
            rt,
            run_inside_schedule,
            None,
            None,
            &mut state as *mut State as *mut std::ffi::c_void,
            None,
        ));

        // Enter the runtime enough times for Hermes to schedule an idle GC.
        for _ in 0..20_000 {
            hermes__Object__Release(hermes__Runtime__Global(rt));
        }

        assert_eq!(state.run_result, Some(false));
        assert!(!hermes__Runtime__HasPendingError(rt));
        hermes__Runtime__Delete(rt);
    }
}
