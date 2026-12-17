#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayStatus {
    Fresh,
    Duplicate,
    TooOld,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayError {
    Exhausted,
}

#[derive(Debug, Clone)]
pub struct NonceCounter {
    next: u64,
}

impl NonceCounter {
    pub fn new() -> Self {
        Self { next: 0 }
    }

    pub fn next_nonce(&mut self) -> Result<u64, ReplayError> {
        if self.next == u64::MAX {
            return Err(ReplayError::Exhausted);
        }

        let nonce = self.next;
        self.next += 1;

        Ok(nonce)
    }
}

impl Default for NonceCounter {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct ReplayWindow {
    highest: Option<u64>,
    bitmap: u128,
}

impl ReplayWindow {
    pub fn new() -> Self {
        Self {
            highest: None,
            bitmap: 0,
        }
    }

    // 僅在訊息已通過 AEAD 認證後呼叫。
    pub fn accept_authenticated(&mut self, sequence: u64) -> ReplayStatus {
        let highest = match self.highest {
            Some(value) => value,
            None => {
                self.highest = Some(sequence);
                self.bitmap = 1;
                return ReplayStatus::Fresh;
            }
        };

        if sequence > highest {
            let shift = sequence - highest;

            self.bitmap = if shift >= 128 {
                1
            } else {
                (self.bitmap << shift as u32) | 1
            };

            self.highest = Some(sequence);
            return ReplayStatus::Fresh;
        }

        let age = highest - sequence;

        if age >= 128 {
            return ReplayStatus::TooOld;
        }

        let mask = 1u128 << age as u32;

        if self.bitmap & mask != 0 {
            ReplayStatus::Duplicate
        } else {
            self.bitmap |= mask;
            ReplayStatus::Fresh
        }
    }
}

impl Default for ReplayWindow {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_new_sequence() {
        let mut window = ReplayWindow::new();

        assert_eq!(window.accept_authenticated(10), ReplayStatus::Fresh);
    }

    #[test]
    fn detects_duplicate_sequence() {
        let mut window = ReplayWindow::new();

        window.accept_authenticated(10);

        assert_eq!(window.accept_authenticated(10), ReplayStatus::Duplicate);
    }

    #[test]
    fn accepts_out_of_order_sequence() {
        let mut window = ReplayWindow::new();

        window.accept_authenticated(100);

        assert_eq!(window.accept_authenticated(98), ReplayStatus::Fresh);

        assert_eq!(window.accept_authenticated(99), ReplayStatus::Fresh);

        assert_eq!(window.accept_authenticated(98), ReplayStatus::Duplicate);
    }

    #[test]
    fn rejects_too_old_sequence() {
        let mut window = ReplayWindow::new();

        window.accept_authenticated(1);
        window.accept_authenticated(130);

        assert_eq!(window.accept_authenticated(1), ReplayStatus::TooOld);
    }

    #[test]
    fn handles_large_sequence_jump() {
        let mut window = ReplayWindow::new();

        window.accept_authenticated(10);
        window.accept_authenticated(1000);

        assert_eq!(window.accept_authenticated(10), ReplayStatus::TooOld);
    }

    #[test]
    fn nonce_counter_increments() {
        let mut counter = NonceCounter::new();

        assert_eq!(counter.next_nonce(), Ok(0));
        assert_eq!(counter.next_nonce(), Ok(1));
        assert_eq!(counter.next_nonce(), Ok(2));
    }

    #[test]
    fn nonce_counter_never_wraps() {
        let mut counter = NonceCounter { next: u64::MAX - 1 };

        assert_eq!(counter.next_nonce(), Ok(u64::MAX - 1));

        assert_eq!(counter.next_nonce(), Err(ReplayError::Exhausted));
    }
}
