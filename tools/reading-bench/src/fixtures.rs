use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const NOTES: [&str; 4] = ["01-note.md", "02-report.md", "03-mixed.md", "04-scope.md"];

// Byte-for-byte port of Pi Web Markdown's scripts/reading-fixtures.mjs.
fn sample(bytes: usize, title: &str, body: &str) -> String {
    const END: &str = "\n<a id=\"end\"></a>\n\n## End\n\n末尾检索标记：TIM1_CCR4\n";
    let mut text = format!("# {title}\n\n[跳至末尾](#end)\n\n");
    for i in 1.. {
        let section = format!("## {title} {i}\n\n{body}\n\n");
        if text.len() + section.len() + END.len() > bytes {
            break;
        }
        text.push_str(&section);
    }
    text.push_str(&" ".repeat(bytes - END.len() - text.len()));
    text.push_str(END);
    text
}

fn notes() -> [String; 4] {
    let note = "在 PWM 周期内调整 ADC 采样时刻，比较不同负载下的电流波形。记录触发源、采样时间与放大器建立时间。\n\n\
                - 板卡：STM32G474\n- 记录通道：A 相电流、B 相电流\n- 对照组：保持母线电压不变";
    let observation = "在低速运行时，分别记录实际转速、给定转速以及电流环输出。切换负载后检查稳态偏差和瞬态响应，比较两组记录的采样周期。";
    let report = format!(
        "### 观察\n\n{}\n\n> **复核要点**：保留原始记录与测试条件，区分观察结果和推测。",
        observation.repeat(12)
    );
    let code = "if (ready) {\n    samples[index++] = read_adc();\n}\n".repeat(12);
    let mut mixed = format!("```c\n{code}```\n\n| 通道 | 寄存器 | 计数值 |\n| --- | --- | ---: |");
    for i in 0..16 {
        mixed.push_str(&format!("\n| CH{i} | ADC_DR | {} |", 1024 + i));
    }
    [
        sample(100 * 1024, "电流采样记录", note),
        sample(1024 * 1024, "电机控制实验报告", &report),
        sample(3 * 1024 * 1024, "寄存器和测量值", &mixed),
        scope_note(),
    ]
}

fn scope_note() -> String {
    let mut text = String::from(
        r#"# PWM 同步采样：零点漂移复核

> 全部为合成数据。先看[波形](#waveform)，再核对表格第 64、65 行的相位。

## 触发与换算

采样周期为 $T_s = 50\,\mu s$。用 12 位 ADC 记录电流，零点码为 2048，参考电压为 3.3 V。

$$
I = \frac{(N - 2048) V_{ref}}{4095 G R_s}
$$

```c
static float current_a(uint16_t raw) {
    const float gain = 20.0f, shunt = 0.005f;
    return ((int)raw - 2048) * 3.3f / (4095.0f * gain * shunt);
}
```

## Waveform

![黄色：PWM；青色：电流纹波（模拟示波器）](assets/waveform.bmp)

## 采样记录

| 序号 | 触发源 | 延迟 (µs) | A 相原始码 | B 相原始码 | 放大器增益 | 复核说明 |
| ---: | --- | ---: | ---: | ---: | ---: | --- |
"#,
    );
    // Cross multiple preview chunks, including a partial final chunk.
    for i in 1..=513 {
        let delay = (i - 1) % 50;
        let delta = 4 * delay.min(50 - delay) - 50;
        text.push_str(&format!(
            "| {i} | TIM1 CH4 | {delay} | {} | {} | 20 | 比较开关边沿与采样点 |\n",
            2048 + delta,
            2048 - delta
        ));
    }
    text.push_str("\n## 复核结论\n\n- [ ] 对照触发寄存器 `TIM1_CCR4` 与末行记录。\n");
    format!("\u{feff}{}", text.replace('\n', "\r\n"))
}

// Synthetic scope capture. Uncompressed 24-bit BMP: bottom-up BGR, aligned rows.
fn waveform() -> Vec<u8> {
    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 200;
    let mut bmp = vec![0; 54];
    bmp[..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&(54 + WIDTH * HEIGHT * 3).to_le_bytes());
    bmp[10] = 54;
    bmp[14] = 40;
    bmp[18..22].copy_from_slice(&WIDTH.to_le_bytes());
    bmp[22..26].copy_from_slice(&HEIGHT.to_le_bytes());
    bmp[26] = 1;
    bmp[28] = 24;
    for y in (0..HEIGHT).rev() {
        for x in 0..WIDTH {
            let phase = x % 160;
            let pwm = if phase < 80 { 20 } else { 80 };
            let ripple = 175 - phase.min(160 - phase) * 3 / 4;
            let pixel = if y.abs_diff(pwm) <= 1 || (phase % 80 == 0 && (20..80).contains(&y)) {
                [40, 225, 255]
            } else if y.abs_diff(ripple) <= 1 {
                [240, 210, 30]
            } else if x % 40 == 0 || y % 20 == 0 {
                [70, 62, 48]
            } else {
                [30, 22, 14]
            };
            bmp.extend_from_slice(&pixel);
        }
    }
    bmp
}

// Never accept a note path or reuse a previous run's (possibly edited) files.
pub fn generate() -> io::Result<PathBuf> {
    if !Path::new("tools/reading-bench/Cargo.toml").is_file() {
        return Err(io::Error::other("run reading-bench from the gpmd root"));
    }
    let base = Path::new("target/reading-bench");
    fs::create_dir_all(base)?;
    for n in 1.. {
        let dir = base.join(format!("fixtures-{n}"));
        match fs::create_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        }
        fs::create_dir(dir.join("assets"))?;
        fs::File::create_new(dir.join("assets/waveform.bmp"))?.write_all(&waveform())?;
        for (name, text) in NOTES.into_iter().zip(notes()) {
            fs::File::create_new(dir.join(name))?.write_all(text.as_bytes())?;
        }
        return Ok(dir);
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{parse_with_lines, Block};

    #[test]
    fn matches_pi_web_samples() {
        // FNV-1a fingerprints of the original generator's files (including padding).
        let expected = [
            (102400, 0xd4c9527661263c9d),
            (1048576, 0x0c14285fa1e0f249),
            (3145728, 0xbf60c57c07dbfc9a),
        ];
        for (text, (bytes, hash)) in notes().iter().zip(expected) {
            assert_eq!(text.len(), bytes);
            let actual = text.bytes().fold(0xcbf29ce484222325u64, |acc, b| {
                (acc ^ u64::from(b)).wrapping_mul(0x100000001b3)
            });
            assert_eq!(actual, hash);
        }
    }

    #[test]
    fn scope_covers_windows_and_rich_blocks() {
        let text = scope_note();
        assert!(text.starts_with('\u{feff}'));
        assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
        assert!(text.ends_with("\r\n"));
        let blocks = parse_with_lines(&text).0.blocks;
        assert!(blocks.iter().any(|b| matches!(b, Block::Math { .. })));
        assert!(blocks
            .iter()
            .any(|b| matches!(b, Block::CodeBlock(c) if c.language.as_deref() == Some("c"))));
        assert!(blocks
            .iter()
            .any(|b| matches!(b, Block::Image(i) if i.url.as_ref() == "assets/waveform.bmp")));
        let rows: usize = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Table(t) => Some(t.rows.len()),
                _ => None,
            })
            .sum();
        assert_eq!(rows, 513);
    }
}
