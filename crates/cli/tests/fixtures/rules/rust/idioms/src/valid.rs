pub fn single_branch(x: Mode) -> u8 {
    if x == Mode::Fast { 1 } else { 2 }
}

pub fn different_vars(a: Mode, b: Mode) -> u8 {
    if a == Mode::Fast {
        1
    } else if b == Mode::Slow {
        2
    } else {
        3
    }
}

pub fn constants(n: u32) -> u8 {
    if n == u32::MAX {
        1
    } else if n == u32::MIN {
        2
    } else {
        3
    }
}

pub fn uses_match(x: Mode) -> u8 {
    match x {
        Mode::Fast => 1,
        Mode::Slow => 2,
        Mode::Idle => 3,
    }
}

pub fn uses_guard(m: Member) -> Bytes {
    match m {
        Member::Property(p) if p.wide() => Bytes::WIDE,
        Member::Property(_) => Bytes::NONE,
    }
}

pub fn single_line_ternary(m: Member) -> Bytes {
    match m {
        Member::Property(p) => if p.wide() { Bytes::WIDE } else { Bytes::NONE },
    }
}

pub fn already_guarded(b: u8, p: usize, lim: usize) -> usize {
    match b {
        b'*' if p < lim => {
            if p == 0 { 2 } else { 1 }
        }
        _ => 0,
    }
}

pub fn or_pattern(m: Mode) -> u8 {
    match m {
        Mode::A | Mode::B => {
            if check() { 1 } else { 2 }
        }
        Mode::C => 3,
    }
}

pub fn multi_statement(m: Mode) -> u8 {
    match m {
        Mode::A => {
            let x = compute();
            if x > 0 { 1 } else { 2 }
        }
        Mode::B => 0,
    }
}

pub fn if_let_inside(m: Mode) -> u8 {
    match m {
        Mode::A => {
            if let Some(x) = next() { x } else { 0 }
        }
        Mode::B => 0,
    }
}

pub fn else_if_chain(m: Mode) -> u8 {
    match m {
        Mode::A => {
            if a() { 1 } else if b() { 2 } else { 3 }
        }
        Mode::B => 0,
    }
}

pub fn multi_stmt_branches(m: Mode) -> u8 {
    match m {
        Mode::A => {
            if flag() {
                record();
                1
            } else {
                record();
                2
            }
        }
        Mode::B => 0,
    }
}
