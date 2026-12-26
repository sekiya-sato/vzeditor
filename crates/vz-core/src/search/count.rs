//! 一致件数と、一致がある行の索引（件数の表示とスクロールバーの目印に使う）。

use super::SearchPattern;
use std::time::Instant;

/// 一致がある行と、その行より前の一致の件数。大きさは一致のある行数に比例する。
#[derive(Default)]
pub struct MatchIndex {
    rows: Vec<usize>,
    before: Vec<usize>,
    total: usize,
}

impl MatchIndex {
    /// 行 `row` で始まる一致を 1 件加える（行の昇順に呼ぶ）。
    pub(super) fn push(&mut self, row: usize) {
        if self.rows.last() != Some(&row) {
            self.rows.push(row);
            self.before.push(self.total);
        }
        self.total += 1;
    }

    pub fn total(&self) -> usize {
        self.total
    }

    /// 一致が始まる行（昇順、重複なし）。
    pub fn rows(&self) -> &[usize] {
        &self.rows
    }

    /// 行 `row` より前の件数。その行に一致が無ければ None。
    pub(super) fn before_row(&self, row: usize) -> Option<usize> {
        self.rows.binary_search(&row).ok().map(|i| self.before[i])
    }
}

/// 行単位の検索の一致を、期限で区切りながら数える（本文の写しを作らず UI のスレッドで進める）。
#[derive(Default)]
pub struct LineCounter {
    index: MatchIndex,
    next: usize,
}

impl LineCounter {
    /// 続きの行から数え、最後の行まで終えたら true。期限を過ぎても少しは進める。
    pub fn advance(&mut self, pattern: &SearchPattern, lines: &[String], until: Instant) -> bool {
        // 時刻の確認を減らすため、この量ごとに期限を見る
        const CHUNK_BYTES: usize = 64 * 1024;
        let mut bytes = 0;
        while let Some(line) = lines.get(self.next) {
            for _ in pattern.matches(line) {
                self.index.push(self.next);
            }
            self.next += 1;
            // 空行だけが続いても進んだ量に数える
            bytes += line.len() + 32;
            if bytes >= CHUNK_BYTES {
                if Instant::now() >= until {
                    break;
                }
                bytes = 0;
            }
        }
        self.next >= lines.len()
    }

    pub fn index(&self) -> &MatchIndex {
        &self.index
    }

    /// 行 `row`（本文 `line`）のバイト範囲がちょうど一致なら、先頭から何件目か（1 始まり）。
    pub fn hit_number(
        &self,
        pattern: &SearchPattern,
        row: usize,
        line: &str,
        range: std::ops::Range<usize>,
    ) -> Option<usize> {
        let before = self.index.before_row(row)?;
        let nth = pattern
            .matches(line)
            .take_while(|hit| hit.start() <= range.start)
            .position(|hit| hit.range() == range)?;
        Some(before + nth + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchOptions;

    #[test]
    fn counter_resumes_and_numbers_hits() {
        let lines: Vec<String> = (0..5000)
            .map(|i| if i % 2 == 0 { "猫と猫 cat" } else { "" }.to_string())
            .collect();
        let pattern = SearchPattern::new("猫", &SearchOptions::default()).unwrap();
        let mut counter = LineCounter::default();
        // 期限切れでも毎回進み、分けて数えても結果は同じ
        let past = Instant::now();
        let mut steps = 1;
        while !counter.advance(&pattern, &lines, past) {
            steps += 1;
        }
        assert!(steps > 1);
        assert_eq!(counter.index().total(), 5000);
        assert_eq!(counter.index().rows().len(), 2500);
        assert_eq!(counter.index().rows()[..3], [0, 2, 4]);
        let number = |row: usize, range| counter.hit_number(&pattern, row, &lines[row], range);
        assert_eq!(number(0, 0..3), Some(1));
        assert_eq!(number(2, 6..9), Some(4));
        // 一致とずれた範囲・一致の無い行
        assert_eq!(number(2, 0..6), None);
        assert_eq!(number(1, 0..0), None);
    }
}
