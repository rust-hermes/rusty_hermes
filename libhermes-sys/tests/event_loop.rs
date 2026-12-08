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
            let msg = hermes__Runtime__GetAndClearErrorMessage(state.rt);
            assert!(!msg.is_null());
        }
        state.run_result = Some(ok);
        hermes__Task__Delete(task);
    }
}

fn idle_gc_config() -> HermesRuntimeConfig {
    HermesRuntimeConfig {
        enable_eval: true,
        es6_proxy: true,
        intl: true,
        microtask_queue: true,
        enable_generator: true,
        enable_block_scoping: false,
        enable_hermes_internal: true,
        enable_hermes_internal_test_methods: false,
        max_num_registers: 128 * 1024,
        enable_jit: false,
        force_jit: false,
        jit_threshold: 1 << 5,
        jit_memory_limit: 32 << 20,
        enable_async_generators: false,
        bytecode_warmup_percent: 0,
        randomize_memory_layout: false,
        idle_time_gc: true,
    }
}

#[test]
fn task_cannot_run_inside_schedule_callback() {
    unsafe {
        let rt = hermes__Runtime__NewWithConfig(&idle_gc_config());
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
