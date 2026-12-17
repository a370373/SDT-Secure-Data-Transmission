//! CP2102 UART configuration types.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataBits {
    Five,
    Six,
    Seven,
    Eight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    None,
    Odd,
    Even,
    Mark,
    Space,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopBits {
    One,
    OnePointFive,
    Two,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UartConfig {
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
}

impl Default for UartConfig {
    fn default() -> Self {
        Self {
            baud_rate: 9_600,
            data_bits: DataBits::Eight,
            parity: Parity::None,
            stop_bits: StopBits::One,
        }
    }
}

impl UartConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.baud_rate == 0 {
            return Err("baud rate must be greater than zero");
        }

        if self.stop_bits == StopBits::OnePointFive && self.data_bits != DataBits::Five {
            return Err("1.5 stop bits requires 5 data bits");
        }

        Ok(())
    }

    /// Encode the CP210x SET_LINE_CTL wValue field.
    pub(crate) fn line_control_value(&self) -> u16 {
        let data_bits = match self.data_bits {
            DataBits::Five => 5,
            DataBits::Six => 6,
            DataBits::Seven => 7,
            DataBits::Eight => 8,
        };

        let parity = match self.parity {
            Parity::None => 0,
            Parity::Odd => 1,
            Parity::Even => 2,
            Parity::Mark => 3,
            Parity::Space => 4,
        };

        let stop_bits = match self.stop_bits {
            StopBits::One => 0,
            StopBits::OnePointFive => 1,
            StopBits::Two => 2,
        };

        ((data_bits as u16) << 8) | ((parity as u16) << 4) | stop_bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_9600_8n1() {
        assert_eq!(
            UartConfig::default(),
            UartConfig {
                baud_rate: 9_600,
                data_bits: DataBits::Eight,
                parity: Parity::None,
                stop_bits: StopBits::One,
            }
        );
    }

    #[test]
    fn encodes_default_line_control_as_8n1() {
        assert_eq!(UartConfig::default().line_control_value(), 0x0800);
    }

    #[test]
    fn encodes_even_parity_and_two_stop_bits() {
        let config = UartConfig {
            baud_rate: 9_600,
            data_bits: DataBits::Seven,
            parity: Parity::Even,
            stop_bits: StopBits::Two,
        };

        assert_eq!(config.line_control_value(), 0x0722);
    }

    #[test]
    fn accepts_one_point_five_stop_bits_with_five_data_bits() {
        let config = UartConfig {
            baud_rate: 9_600,
            data_bits: DataBits::Five,
            parity: Parity::None,
            stop_bits: StopBits::OnePointFive,
        };

        assert!(config.validate().is_ok());
        assert_eq!(config.line_control_value(), 0x0501);
    }

    #[test]
    fn rejects_one_point_five_stop_bits_with_eight_data_bits() {
        let config = UartConfig {
            baud_rate: 9_600,
            data_bits: DataBits::Eight,
            parity: Parity::None,
            stop_bits: StopBits::OnePointFive,
        };

        assert!(config.validate().is_err());
    }

    #[test]
    fn rejects_zero_baud_rate() {
        let config = UartConfig {
            baud_rate: 0,
            ..UartConfig::default()
        };

        assert!(config.validate().is_err());
    }
}
