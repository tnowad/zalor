//! Which pictures are the same, or look the same: by their contents and by a 64-bit
//! difference hash of a shrunk copy.

/// What is compared of one picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    /// A hash of the file.
    pub content: [u8; 16],
    /// Which neighbouring cells of a 9 by 8 grey copy get brighter.
    pub look: u64,
    pub pixels: u64,
    pub bytes: u64,
}

/// Look hashes this many bits apart or less are alike.
pub const NEAR_BITS: u32 = 5;

/// A hash with almost no steps (a flat or plain gradient picture) says too little to compare.
fn telling(look: u64) -> bool {
    (6..=58).contains(&look.count_ones())
}

/// The groups of two or more: indexes into `all`, the best first, and whether all of a group
/// are the same file. Every member is near the first, so a chain of small steps does not join
/// pictures that differ.
pub fn group_similar(all: &[Fingerprint]) -> Vec<(bool, Vec<usize>)> {
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse((all[i].pixels, all[i].bytes)));
    let mut taken = vec![false; all.len()];
    let mut groups = Vec::new();
    for (at, &first) in order.iter().enumerate() {
        if taken[first] {
            continue;
        }
        let a = all[first];
        let mut members = vec![first];
        let mut exact = true;
        for &other in &order[at + 1..] {
            let b = all[other];
            let same = a.content == b.content;
            let near = telling(a.look)
                && telling(b.look)
                && (a.look ^ b.look).count_ones() <= NEAR_BITS;
            if !taken[other] && (same || near) {
                taken[other] = true;
                exact &= same;
                members.push(other);
            }
        }
        if members.len() > 1 {
            groups.push((exact, members));
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(content: u8, look: u64, pixels: u64) -> Fingerprint {
        Fingerprint {
            content: [content; 16],
            look,
            pixels,
            bytes: pixels,
        }
    }

    #[test]
    fn same_files_and_near_looks_group_with_the_best_first() {
        let look = 0x0f0f_0f0f_0f0f_0f0f;
        let all = [
            print(1, look, 100),
            print(1, look, 100),
            print(2, look ^ 0b11, 400),
            print(3, !look, 900),
        ];
        assert_eq!(group_similar(&all), vec![(false, vec![2, 0, 1])]);
        assert_eq!(group_similar(&all[..2]), vec![(true, vec![0, 1])]);
    }

    #[test]
    fn flat_pictures_group_only_when_identical_and_chains_do_not_join() {
        let all = [print(1, 0, 10), print(2, 0, 10)];
        assert!(group_similar(&all).is_empty());
        let base = 0x0f0f_0f0f_0f0f_0f0f_u64;
        let all = [
            print(1, base, 30),
            print(2, base ^ 0x1f, 20),
            print(3, base ^ 0x3ff, 10),
        ];
        assert_eq!(group_similar(&all), vec![(false, vec![0, 1])]);
    }
}
