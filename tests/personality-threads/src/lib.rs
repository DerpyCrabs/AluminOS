#[cfg(test)]
mod tests {
    use aluminos_libc_thread_runtime::*;
    #[test] fn default_is_guarded_megabyte() {
        assert_eq!(StackRequest::new(0,0,0), Ok(StackRequest { bytes: 1024*1024, guard:4096 }));
    }
    #[test] fn explicit_sizes_round_and_small_stacks_fail() {
        assert_eq!(StackRequest::new(0,1048577,1), Ok(StackRequest { bytes:1052672, guard:4096 }));
        assert_eq!(StackRequest::new(0,16384,0), Err(Error::Invalid));
        assert_eq!(StackRequest::new(0,1048575,0), Err(Error::Invalid));
        assert_eq!(StackRequest::new(0,4096,0), Err(Error::Invalid));
        assert_eq!(StackRequest::new(0,usize::MAX,0), Err(Error::Invalid));
    }
    #[test] fn raw_stack_is_not_authority() {
        assert_eq!(StackRequest::new(0x100000,1024*1024,4096), Err(Error::Unsupported));
        assert_eq!(StackRequest::new(0,1024*1024,8192), Err(Error::Unsupported));
    }
    #[test] fn stack_admission_excludes_guards_and_overflow() {
        let s=StackInfo { base:0x4000, size:0x10000 };
        assert!(s.contains(0x4000,0x10000));
        assert!(!s.contains(0x3fff,1));
        assert!(!s.contains(0x14000,1));
        assert!(!s.contains(usize::MAX-3,8));
    }
    #[test] fn mapping_admission_checks_owner_size_and_remaining() {
        use mapping::*;
        let base=0x100000;
        let owner=Some(StackInfo{base,size:MIN_STACK});
        assert!(admits_stack(owner,base+MAPPING_ALLOWANCE));
        assert!(!admits_stack(owner,base+MAPPING_ALLOWANCE-1));
        assert!(!admits_stack(owner,base+MIN_STACK));
        assert!(!admits_stack(None,base+MIN_STACK-1));
        assert!(!admits_stack(Some(StackInfo{base,size:16384}),base+16383));
        assert!(!admits_stack(Some(StackInfo{base,size:MIN_STACK-1}),base+MIN_STACK-2));
        assert!(!admits_stack(Some(StackInfo{base:usize::MAX-8,size:MIN_STACK}),usize::MAX-1));
    }
    #[test] fn mapping_success_preserves_value() {
        fn fatal()->! { panic!("unexpected fatal") }
        assert_eq!(mapping::mapping_result(Ok::<_,()>(27),fatal),27);
    }
    #[test] fn mapping_failure_is_terminal() {
        // Subprocess validates the production terminal-result helper, not Host
        // hardware or Rust-unwinding-as-fatal. Destructor marks forbidden cleanup.
        if std::env::var_os("ALUMINOS_MAPPING_FATAL_CHILD").is_some() {
            struct Cleanup;
            impl Drop for Cleanup {fn drop(&mut self){std::process::exit(74);}}
            fn fatal()->!{std::process::exit(73)}
            let _cleanup=Cleanup;
            mapping::mapping_result::<(),()>(Err(()),fatal);
            std::process::exit(75);
        }
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","tests::mapping_failure_is_terminal"])
            .env("ALUMINOS_MAPPING_FATAL_CHILD","1").status().unwrap();
        assert_eq!(status.code(),Some(73),"fatal must occur before outer cleanup");
    }

}
