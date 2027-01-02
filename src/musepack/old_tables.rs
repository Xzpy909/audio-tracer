//! The codes of version 4 to 6. They are from libmpcdec, see LICENSE-MUSEPACK.

use super::tables::Book;

/// What the kind of a band is, for the lowest 11 bands
pub const LOW_KINDS: Book = &[
    (1, &[1]),
    (5, &[3]),
    (6, &[4]),
    (7, &[7]),
    (8, &[8]),
    (9, &[9]),
    (10, &[10]),
    (11, &[11]),
    (12, &[12]),
    (13, &[13]),
    (14, &[14, 17]),
    (5, &[5, 6]),
    (3, &[0]),
    (2, &[2]),
];

/// The same for the 12 bands after them
pub const MIDDLE_KINDS: Book =
    &[(1, &[1]), (2, &[0]), (3, &[2]), (4, &[3]), (5, &[4]), (6, &[5]), (7, &[6, 17])];

/// The same for the highest ones
pub const HIGH_KINDS: Book = &[(1, &[0]), (2, &[1]), (3, &[2, 17])];

/// Which thirds of a band have the same scale as the one before, as in version 7, and then a bit for
/// whether only the changes of the scales are stored
pub const SHARED: Book = &[(1, &[7]), (2, &[3]), (5, &[1, 2]), (6, &[0, 6]), (5, &[4]), (3, &[5])];

/// How a scale differs from the one before
pub const SCALES: Book = &[
    (3, &[1]),
    (4, &[3]),
    (5, &[5, -3]),
    (4, &[-2, 4]),
    (3, &[-1, 2]),
    (5, &[-5]),
    (6, &[6, -6]),
    (4, &[-4]),
    (2, &[0]),
];

/// The samples for each kind from 1 to 7
pub const SAMPLES: [Book; 7] =
    [SAMPLES_1, SAMPLES_2, SAMPLES_3, SAMPLES_4, SAMPLES_5, SAMPLES_6, SAMPLES_7];

const SAMPLES_1: Book = &[(1, &[0]), (2, &[-1, 1])];

const SAMPLES_2: Book = &[(2, &[0]), (3, &[2, -2]), (2, &[1, -1])];

const SAMPLES_3: Book = &[(2, &[0]), (3, &[-2]), (4, &[2]), (5, &[-3, 3]), (2, &[-1, 1])];

const SAMPLES_4: Book = &[(4, &[3, -3]), (3, &[1, -1, 2, -2]), (4, &[-4, 4]), (2, &[0])];

const SAMPLES_5: Book = &[
    (4, &[-2]),
    (5, &[-5]),
    (6, &[-7, 7]),
    (4, &[-3, 3]),
    (5, &[-6, 6]),
    (4, &[4]),
    (3, &[0, 1, -1]),
    (4, &[-4, 5]),
    (3, &[2]),
];

const SAMPLES_6: Book = &[
    (5, &[-4, 5, -5]),
    (6, &[10, -10]),
    (5, &[-6, 6, 7, -7, -8]),
    (6, &[-11]),
    (7, &[14, -14]),
    (5, &[8]),
    (6, &[11, -13]),
    (4, &[0, 1, -1, 3, 2]),
    (5, &[-9]),
    (6, &[12, 13]),
    (4, &[-3, -2]),
    (5, &[9]),
    (6, &[-12]),
    (7, &[15, -15]),
    (4, &[4]),
];

const SAMPLES_7: Book = &[
    (8, &[28, 26]),
    (7, &[-20]),
    (6, &[8, -8, -9, 9]),
    (7, &[20, 21]),
    (6, &[-10, -11, 10, 11]),
    (7, &[-21]),
    (8, &[29, -29]),
    (6, &[13, -13, -12, 12]),
    (7, &[-22, 22]),
    (6, &[14, 15, -14]),
    (7, &[-23, 23]),
    (6, &[-15, -16, 16]),
    (7, &[27, -27]),
    (6, &[17, -17]),
    (8, &[-30, 30]),
    (7, &[24]),
    (6, &[-18]),
    (5, &[-1, 1]),
    (7, &[-24, 25]),
    (6, &[18]),
    (5, &[-3, 3, 5, 0, -2]),
    (6, &[19, -19]),
    (5, &[-5, -4, -7, 2, 4, 7]),
    (7, &[-25, -26, -28]),
    (8, &[-31, 31]),
    (5, &[6, -6]),
];
