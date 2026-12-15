//! Pen/brush model, rewritten from the behaviour of `rmdocs.compile.brush`
//! (itself derived from maxio/rmc).  Each stroke is split into short polylines
//! whose width, colour and opacity follow the reMarkable pen that drew them.

pub fn lookup_pen_color(color: u32, explicit: Option<[u8; 4]>) -> [u8; 4] {
    if let Some(rgba) = explicit {
        return rgba;
    }
    let rgb = match color {
        0 => [0, 0, 0],
        1 => [144, 144, 144],
        2 => [255, 255, 255],
        3 => [251, 247, 25],
        4 => [0, 255, 0],
        5 => [255, 192, 203],
        6 => [78, 105, 201],
        7 => [179, 62, 57],
        8 => [125, 125, 125],
        10 => [161, 216, 125],
        11 => [139, 208, 229],
        12 => [183, 130, 205],
        13 => [247, 232, 81],
        _ => [0, 0, 0],
    };
    [rgb[0], rgb[1], rgb[2], 255]
}

fn clamp(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

fn direction_to_tilt(direction: f64) -> f64 {
    direction * std::f64::consts::TAU / 255.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineCap {
    Round,
    Square,
}

impl LineCap {
    /// PDF `J` operand.
    pub fn pdf_code(self) -> u8 {
        match self {
            LineCap::Round => 1,
            LineCap::Square => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PenKind {
    Brush,
    Pencil,
    Ballpoint,
    Marker,
    Fineliner,
    Highlighter,
    Eraser,
    MechanicalPencil,
    EraseArea,
    Calligraphy,
    Shader,
}

#[derive(Debug, Clone)]
pub struct Pen {
    kind: PenKind,
    base_width: f64,
    base_color: [u8; 4],
    segment_length: usize,
    base_opacity: f64,
    linecap: LineCap,
}

impl Pen {
    pub fn create(tool: u32, color: [u8; 4], thickness_scale: f64) -> Result<Self, String> {
        let mut pen = match tool {
            0 | 12 => Self::base(PenKind::Brush, thickness_scale, color),
            1 | 14 => {
                let mut pen = Self::base(PenKind::Pencil, thickness_scale, color);
                pen.segment_length = 2;
                pen
            }
            2 | 15 => {
                let mut pen = Self::base(PenKind::Ballpoint, thickness_scale, color);
                pen.segment_length = 5;
                pen
            }
            3 | 16 => {
                let mut pen = Self::base(PenKind::Marker, thickness_scale, color);
                pen.segment_length = 3;
                pen
            }
            4 | 17 => Self::base(PenKind::Fineliner, thickness_scale * 1.8, color),
            5 | 18 => {
                let mut pen = Self::base(PenKind::Highlighter, 15.0, color);
                pen.linecap = LineCap::Square;
                pen.base_opacity = 0.3;
                pen
            }
            6 => {
                let mut pen = Self::base(PenKind::Eraser, thickness_scale * 2.0, color);
                pen.linecap = LineCap::Square;
                pen
            }
            7 | 13 => {
                let mut pen = Self::base(PenKind::MechanicalPencil, thickness_scale.powi(2), color);
                pen.base_opacity = 0.7;
                pen
            }
            8 => {
                let mut pen = Self::base(PenKind::EraseArea, thickness_scale, color);
                pen.linecap = LineCap::Square;
                pen.base_opacity = 0.0;
                pen
            }
            21 => {
                let mut pen = Self::base(PenKind::Calligraphy, thickness_scale, color);
                pen.segment_length = 2;
                pen
            }
            23 => {
                let mut pen = Self::base(PenKind::Shader, 12.0, color);
                pen.linecap = LineCap::Round;
                pen.base_opacity = 0.1;
                pen
            }
            other => return Err(format!("unknown pen tool {other}")),
        };
        match pen.kind {
            PenKind::Brush | PenKind::Calligraphy => pen.segment_length = 2,
            PenKind::Pencil => pen.segment_length = 2,
            _ => {}
        }
        Ok(pen)
    }

    fn base(kind: PenKind, width: f64, color: [u8; 4]) -> Self {
        Self {
            kind,
            base_width: width,
            base_color: color,
            segment_length: 1000,
            base_opacity: 1.0,
            linecap: LineCap::Round,
        }
    }

    pub fn segment_length(&self) -> usize {
        self.segment_length.max(1)
    }

    pub fn linecap(&self) -> LineCap {
        self.linecap
    }

    pub fn segment_width(
        &self,
        speed: f64,
        direction: f64,
        width: f64,
        pressure: f64,
        last_width: f64,
    ) -> f64 {
        let tilt = direction_to_tilt(direction);
        match self.kind {
            PenKind::Ballpoint => {
                (0.5 + pressure / 255.0) + (width / 4.0) - 0.5 * ((speed / 4.0) / 50.0)
            }
            PenKind::Marker => 0.9 * ((width / 4.0) - 0.4 * tilt) + (0.1 * last_width),
            PenKind::Pencil => {
                let value = 0.7
                    * ((((0.8 * self.base_width) + (0.5 * pressure / 255.0)) * (width / 4.0))
                        - (0.25 * tilt.powf(1.8))
                        - (0.6 * (speed / 4.0) / 50.0));
                let max_width = self.base_width * 10.0;
                if value < max_width {
                    value
                } else {
                    max_width
                }
            }
            PenKind::Brush => {
                0.7 * (((1.0 + (1.4 * pressure / 255.0)) * (width / 4.0))
                    - (0.5 * tilt)
                    - ((speed / 4.0) / 50.0))
            }
            PenKind::Calligraphy => {
                0.9 * (((1.0 + pressure / 255.0) * (width / 4.0)) - 0.3 * tilt) + (0.1 * last_width)
            }
            _ => self.base_width,
        }
    }

    pub fn segment_color(
        &self,
        speed: f64,
        _direction: f64,
        _width: f64,
        pressure: f64,
        _last_width: f64,
    ) -> [u8; 4] {
        match self.kind {
            PenKind::Ballpoint => {
                let mut intensity = 0.1 * -((speed / 4.0) / 35.0) + (1.2 * pressure / 255.0) + 0.5;
                intensity = clamp(intensity);
                let gray = (((intensity - 1.0).abs() * 255.0) as i64).min(60) as u8;
                [gray, gray, gray, 255]
            }
            PenKind::Brush => {
                let mut intensity =
                    ((pressure / 255.0).powf(1.5) - 0.2 * ((speed / 4.0) / 50.0)) * 1.5;
                intensity = clamp(intensity);
                let rev = (intensity - 1.0).abs();
                [
                    (rev * (255.0 - self.base_color[0] as f64)) as u8,
                    (rev * (255.0 - self.base_color[1] as f64)) as u8,
                    (rev * (255.0 - self.base_color[2] as f64)) as u8,
                    self.base_color[3],
                ]
            }
            _ => self.base_color,
        }
    }

    #[cfg(test)]
    pub fn segment_opacity(
        &self,
        speed: f64,
        _direction: f64,
        _width: f64,
        pressure: f64,
        _last_width: f64,
    ) -> f64 {
        match self.kind {
            PenKind::Pencil => {
                let value = 0.1 * -((speed / 4.0) / 35.0) + (pressure / 255.0);
                clamp(value) - 0.1
            }
            _ => self.base_opacity,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_matches_the_remarkable_colours() {
        assert_eq!(lookup_pen_color(6, None), [78, 105, 201, 255]);
        assert_eq!(lookup_pen_color(0, None), [0, 0, 0, 255]);
        assert_eq!(lookup_pen_color(9, None), [0, 0, 0, 255]);
        assert_eq!(lookup_pen_color(6, Some([1, 2, 3, 4])), [1, 2, 3, 4]);
    }

    #[test]
    fn pen_types_get_their_documented_widths_and_segments() {
        let fineliner = Pen::create(4, [0, 0, 0, 255], 2.0).unwrap();
        assert_eq!(fineliner.segment_width(0.0, 0.0, 0.0, 0.0, 0.0), 3.6);
        assert_eq!(fineliner.segment_length(), 1000);

        let ballpoint = Pen::create(2, [0, 0, 0, 255], 2.0).unwrap();
        assert_eq!(ballpoint.segment_length(), 5);
        assert_eq!(ballpoint.segment_width(0.0, 0.0, 4.0, 255.0, 0.0), 2.5);

        let highlighter = Pen::create(5, [255, 0, 0, 255], 2.0).unwrap();
        assert_eq!(highlighter.linecap(), LineCap::Square);
        assert_eq!(highlighter.segment_opacity(0.0, 0.0, 0.0, 0.0, 0.0), 0.3);
        assert_eq!(highlighter.segment_width(0.0, 0.0, 0.0, 0.0, 0.0), 15.0);

        assert!(Pen::create(99, [0, 0, 0, 255], 1.0).is_err());
    }

    #[test]
    fn ballpoint_ink_is_a_dark_grey() {
        let pen = Pen::create(2, [0, 0, 0, 255], 2.0).unwrap();
        let color = pen.segment_color(0.0, 0.0, 0.0, 255.0, 0.0);
        assert_eq!(color, [0, 0, 0, 255]);
        let light = pen.segment_color(0.0, 0.0, 0.0, 0.0, 0.0);
        assert_eq!(light, [60, 60, 60, 255]);
    }
}
