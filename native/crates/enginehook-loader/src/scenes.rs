use enginehook_seam::sitetable::ImageIdentity;

use crate::title_rows::{Missing, Row, row};

/// The code that sets the title's skip flag and leaves the routine, in place
/// of the start argument test.
fn set_flag_code(test: &Row) -> Result<Vec<u8>, Missing> {
    let (at, flag, end) = (test.at, test.field("skip_flag_rva")?, test.field("end_rva")?);
    let mut c = vec![0xc6, 0x05];
    c.extend(((flag as i64 - (at + 7) as i64) as i32).to_le_bytes());
    c.push(1);
    c.extend([0xeb, (end - (at + 9)) as u8]);
    Ok(c)
}

/// The patches `setting` asks for: `(rva, the title's bytes, ours)`.
pub fn patches(setting: &str, observed: &ImageIdentity) -> Result<Vec<(u32, Vec<u8>, Vec<u8>)>, Missing> {
    let mut out = Vec::new();
    if setting != "1" && setting != "all" {
        return Ok(out);
    }
    let mut add = |row: &Row, code: Vec<u8>| {
        out.push((u32::try_from(row.at).map_err(|_| Missing::Row)?, row.bytes().to_vec(), code));
        Ok(())
    };
    let test = row("start-argument-test", observed)?;
    add(&test, set_flag_code(&test)?)?;
    if setting == "all" {
        for name in ["mark-test-0", "mark-test-1"] {
            let row = row(name, observed)?;
            let mut code = row.bytes().to_vec();
            code[4..].fill(0x90);
            add(&row, code)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::title_rows::known;

    #[test]
    fn the_store_is_the_titles_own() {
        let test = row("start-argument-test", &known()).unwrap();
        let code = set_flag_code(&test).unwrap();
        assert_eq!(code, [0xc6, 0x05, 0xd5, 0x5f, 0x2e, 0x05, 0x01, 0xeb, 0x1e]);
        assert_eq!(code.len(), test.bytes().len());
        assert_eq!(Ok(test.at + 5 + usize::from(test.bytes()[4])), test.field("end_rva"));
    }

    #[test]
    fn settings() {
        assert_eq!(patches("", &known()), Ok(Vec::new()));
        assert_eq!(patches("0", &known()), Ok(Vec::new()));
        assert_eq!(patches("1", &known()).unwrap().len(), 1);
        let all = patches("all", &known()).unwrap();
        assert_eq!(all.iter().map(|p| p.0).collect::<Vec<_>>(), [0x221625c, 0x2348f7b, 0x2348fdb]);
        assert_eq!(all[1].2, [0xf6, 0x46, 0x7c, 0x01, 0x90, 0x90]);
        assert_eq!(patches("1", &ImageIdentity::unknown()), Err(Missing::Image));
    }
}
