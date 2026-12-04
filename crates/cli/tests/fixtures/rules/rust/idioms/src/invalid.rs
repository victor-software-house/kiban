pub fn two_arms(x: Mode) -> u8 {
    if x == Mode::Fast {
        1
    } else if x == Mode::Slow {
        2
    } else {
        3
    }
}

pub fn if_let_chain(x: Event) -> u8 {
    if let Event::Open(a) = x {
        a
    } else if let Event::Close(b) = x {
        b
    } else {
        0
    }
}

pub fn three_arms(x: Mode) -> u8 {
    if x == Mode::Fast {
        1
    } else if x == Mode::Slow {
        2
    } else if x == Mode::Idle {
        3
    } else {
        4
    }
}

pub fn matches_macro_head(x: Mode) -> u8 {
    if matches!(x, Mode::Fast | Mode::Slow) {
        1
    } else if x == Mode::Idle {
        2
    } else {
        3
    }
}

pub fn braced_arm(m: Member) -> Bytes {
    match m {
        Member::Property(p) => {
            if p.wide() {
                Bytes::WIDE
            } else {
                Bytes::NONE
            }
        }
    }
}

pub fn braced_simple(m: Mode) -> u8 {
    match m {
        Mode::A => {
            if flag { 1 } else { 2 }
        }
        Mode::B => 3,
    }
}
