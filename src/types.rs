#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub id: u64,
    pub pid: u32,
    pub generation: u64,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub const MAX_PIXELS: usize = 16_777_216;
    pub fn valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && (self.width as usize)
                .checked_mul(self.height as usize)
                .is_some_and(|p| p <= Self::MAX_PIXELS && p.checked_mul(4) == Some(self.rgba.len()))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    Click { x: u32, y: u32 },
    TypeText(String),
}
