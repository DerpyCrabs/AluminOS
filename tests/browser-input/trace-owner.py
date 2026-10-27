#!/usr/bin/env python3
"""Add bounded scalar diagnostics to a disposable Spark source only."""
from pathlib import Path
import socket
import sys

assert socket.gethostname().split('.')[0] == 'spark-a862'
p = Path(sys.argv[1]) / 'kernel/src/browser_owner.rs'
s = p.read_text()
s = s.replace('cell::RefCell,', 'cell::{Cell,RefCell},')
s = s.replace('    pending: VecDeque<crate::browser_input::Command>,',
              '    pending: VecDeque<crate::browser_input::Command>,\n    trace: Cell<u32>,\n    command_trace: Cell<u32>,')
s = s.replace('pending:VecDeque::new()', 'pending:VecDeque::new(),trace:Cell::new(0),command_trace:Cell::new(0)')
s = s.replace('        self.assert_owner();\n        let next = {', '''        self.assert_owner();
        let trace = {
            let input=self.inputs.borrow();
            let n=input.trace.get();
            input.trace.set(n.saturating_add(1));
            n
        };
        if trace < 3 {crate::browser_guest::native_failure(format_args!("input-poll iteration={trace}"));}
        let next = {''')
s = s.replace('            match crate::browser_input::dispatch(command) {', '''            let result=crate::browser_input::dispatch(command);
            let command_trace={let input=self.inputs.borrow();let n=input.command_trace.get();input.command_trace.set(n.saturating_add(1));n};
            if command_trace < 64 {crate::browser_guest::native_failure(format_args!("input-command iteration={trace} command={command:?} result={result:?}"));}
            match result {''')
assert 'input-poll iteration=' in s and 'input-command iteration=' in s
p.chmod(0o644)
p.write_text(s)
