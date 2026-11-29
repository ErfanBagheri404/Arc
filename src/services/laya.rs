//! The System-1 decider: a spoken phrase -> one action label.
//!
//! `laya-home.int8.onnx` (ModernBERT-large decision head, see
//! `C:/Users/mrenm/laya-home-en/INFERENCE_CONTRACT.md` for the exact tensor
//! contract this module ports). The session, tokenizer and question schema
//! live on one worker thread; the app thread hands it phrases through a
//! channel and polls finished decisions. The win: the model's labels and the
//! question file are data — swapping in a retrained checkpoint needs no code.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// One finished phrase → action.
#[derive(Clone, Debug)]
pub struct Decision {
    /// The winning label of the FIRST choice question (the action question).
    pub action: String,
    /// Softmax probability of that label, 0..1.
    pub confidence: f32,
}

pub struct LayaState {
    pub decision: Option<Decision>,
}

/// App handle: push phrases in, take decisions out.
#[derive(Clone)]
pub struct Laya {
    tx: mpsc::Sender<String>,
    shared: Arc<Mutex<LayaState>>,
}

impl Laya {
    pub fn start() -> Laya {
        let shared = Arc::new(Mutex::new(LayaState { decision: None }));
        let worker_shared = Arc::clone(&shared);
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::Builder::new()
            .name("laya".into())
            .spawn(move || run(&rx, &worker_shared))
            .expect("spawn laya thread");
        Laya { tx, shared }
    }

    /// Hand a phrase over for a decision (no-op before the model is loaded).
    pub fn ask(&self, phrase: &str) {
        let _ = self.tx.send(phrase.to_string());
    }

    pub fn poll(&self) -> Option<Decision> {
        self.shared.lock().unwrap().decision.take()
    }
}


/// Where the checkpoint lives: env override, else beside the exe, else the
/// developer copy that the contract was measured against.
fn model_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("ARC_LAYA_DIR") {
        candidates.push(PathBuf::from(dir));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("models/laya"));
        }
    }
    candidates.push(PathBuf::from("C:/Users/mrenm/laya-home-en"));
    candidates.into_iter().find(|p| p.join("questions.json").is_file())
}

fn onnx_file(dir: &std::path::Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "onnx"))
}

/// One multiple-choice question from `questions.json`.
struct Question {
    /// `choice`/`score`/`noul` — the ONNX `qtype` code (0/1/2).
    qtype: i64,
    instructions: String,
    options: Vec<String>,
}

struct Model {
    session: ort::session::Session,
    tok: tokenizers::Tokenizer,
    ids: SpecialIds,
    questions: Vec<Question>,
    max_len: usize,
    head_max_len: usize,
    /// Per-qtype softmax temperature (`rl_agent_config.json`).
    temperature: [f32; 3],
}

/// ModernBERT special tokens, resolved from the tokenizer rather than
/// hard-coded: a retrained checkpoint may shift them.
#[derive(Clone, Copy)]
struct SpecialIds {
    cls: i64,
    sep: i64,
    pad: i64,
    mask: i64,
}

fn load(dir: &std::path::Path) -> Option<Model> {
    let Some(model_path) = onnx_file(dir) else {
        log::warn!("laya: no .onnx in {}", dir.display());
        return None;
    };
    let tok = tokenizers::Tokenizer::from_file(dir.join("tokenizer/tokenizer.json"))
        .or_else(|_| tokenizers::Tokenizer::from_file(dir.join("tokenizer.json")))
        .map_err(|e| log::warn!("laya: tokenizer: {e}"))
        .ok()?;
    let (Some(cls), Some(sep), Some(pad), Some(mask)) = (
        tok.token_to_id("[CLS]"),
        tok.token_to_id("[SEP]"),
        tok.token_to_id("[PAD]"),
        tok.token_to_id("[MASK]"),
    ) else {
        log::warn!("laya: tokenizer has no [CLS]/[SEP]/[PAD]/[MASK]");
        return None;
    };
    let ids = SpecialIds {
        cls: cls as i64,
        sep: sep as i64,
        pad: pad as i64,
        mask: mask as i64,
    };
    let cfg: serde_json::Value = std::fs::read_to_string(dir.join("rl_agent_config.json"))
        .map_err(|e| log::warn!("laya: rl_agent_config: {e}"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).map_err(|e| log::warn!("laya: config json: {e}")).ok())
        .unwrap_or(serde_json::Value::Null);
    let Some(questions) = std::fs::read_to_string(dir.join("questions.json"))
        .map_err(|e| log::warn!("laya: questions.json: {e}"))
        .ok()
        .and_then(|s| parse_questions(&s))
    else {
        log::warn!("laya: bad questions.json");
        return None;
    };
    if questions.is_empty() {
        log::warn!("laya: questions.json has no usable question");
        return None;
    }
    let mut temperature = [1.0f32; 3];
    if let Some(list) = cfg["temperature"].as_array() {
        for (i, v) in list.iter().take(3).enumerate() {
            if let Some(t) = v.as_f64() {
                temperature[i] = (t as f32).clamp(0.5, 5.0);
            }
        }
    }
    // `ort` is built with `load-dynamic`, so the runtime DLL is loaded here
    // rather than linked: beside the exe first, then the model folder.
    let dll = {
        // The test exes live in target/<profile>/deps/ while the copied DLL
        // sits in target/<profile>/ — walk up a level.
        let beside_exe = std::env::current_exe().ok().and_then(|exe| {
            exe.parent().and_then(|d| {
                [
                    d.join("onnxruntime.dll"),
                    d.parent()?.join("onnxruntime.dll"),
                ]
                .into_iter()
                .find(|p| p.is_file())
            })
        });
        match beside_exe.filter(|p| p.is_file()) {
            Some(p) => p,
            None => dir.join("onnxruntime.dll"),
        }
    };
    let env = ort::init_from(&dll)
        .map_err(|e| log::warn!("laya: load {}: {e}", dll.display()))
        .ok()?
        .with_name("laya")
        .build()
        .map_err(|e| log::warn!("laya: ort env: {e}"))
        .ok()?;
    log::info!("laya: ort ready ({})", dll.display());
    let session = ort::session::Session::builder(&env)
        .map_err(|e| log::warn!("laya: session builder: {e}"))
        .ok()?
        .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
        .map_err(|e| log::warn!("laya: optimization level: {e}"))
        .ok()?
        .commit_from_file(&model_path)
        .map_err(|e| log::warn!("laya: commit {}: {e}", model_path.display()))
        .ok()?;
    Some(Model {
        session,
        tok,
        ids,
        questions,
        max_len: cfg["max_len"].as_u64().unwrap_or(1024) as usize,
        head_max_len: cfg["head_max_len"].as_u64().unwrap_or(256) as usize,
        temperature,
    })
}


/// Options are encoded with a leading space and capped at 48 tokens (§3.1).
const OPT_TRUNC: usize = 48;

fn qtype_name(qtype: i64) -> &'static str {
    match qtype {
        1 => "score",
        2 => "noul",
        _ => "choice",
    }
}

fn enc(tok: &tokenizers::Tokenizer, text: &str) -> Vec<i64> {
    tok.encode(text, false)
        .map(|e| e.get_ids().iter().map(|&i| i as i64).collect())
        .unwrap_or_default()
}

/// §4.1-4.2: one row's head = instruction frame + one  per option.
/// Returns the token row and the index of each option's  marker.
fn build_head(
    q: &Question,
    ids: SpecialIds,
    tok: &tokenizers::Tokenizer,
    head_max_len: usize,
) -> (Vec<i64>, Vec<usize>) {
    let template = format!("{} question: {}", qtype_name(q.qtype), q.instructions);
    let mut head_ids = enc(tok, &template);
    let mut opt_spans: Vec<Vec<i64>> = q
        .options
        .iter()
        .map(|o| {
            let mut span = vec![ids.mask];
            span.extend(enc_truncated(tok, &format!(" {o}"), OPT_TRUNC));
            span
        })
        .collect();
    let mut opt_len: usize = opt_spans.iter().map(|v| v.len()).sum();
    // A head that no longer fits the budget clips each option, keeping ≥ 4
    // tokens so the  still stands next to readable evidence.
    if opt_len + 16 > head_max_len {
        let per = ((head_max_len - 16) / opt_spans.len()).max(4);
        for span in &mut opt_spans {
            span.truncate(per);
        }
        opt_len = opt_spans.iter().map(|v| v.len()).sum();
    }
    head_ids.truncate((head_max_len - opt_len).max(8));
    let mut row = vec![ids.cls];
    row.append(&mut head_ids);
    row.push(ids.sep);
    let mut markers = Vec::new();
    for span in &opt_spans {
        markers.push(row.len());
        row.extend_from_slice(span);
    }
    row.push(ids.sep);
    (row, markers)
}

fn enc_truncated(tok: &tokenizers::Tokenizer, text: &str, max: usize) -> Vec<i64> {
    let mut ids = enc(tok, text);
    ids.truncate(max);
    ids
}

/// §4.3: head, then the raw state tokens (front-cut on overflow), then SEP.
fn build_sequence(
    q: &Question,
    ids: SpecialIds,
    tok: &tokenizers::Tokenizer,
    state: &str,
    max_len: usize,
    head_max_len: usize,
) -> (Vec<i64>, Vec<usize>) {
    let (mut row, mut markers) = build_head(q, ids, tok, head_max_len);
    let room = max_len.saturating_sub(row.len() + 1);
    let mut state_ids = enc(tok, state);
    state_ids.truncate(room);
    row.extend(state_ids);
    row.push(ids.sep);
    if row.len() > max_len {
        row.truncate(max_len);
        markers.retain(|&m| m < max_len);
    }
    (row, markers)
}

/// §5.2: divide by the question's temperature, subtract-max softmax.
fn softmax(scores: &[f32], temperature: f32) -> Vec<f32> {
    let t = temperature.max(f32::MIN_POSITIVE);
    let mut z: Vec<f32> = scores.iter().map(|&x| x / t).collect();
    let top = *z.iter().max_by(|a, b| a.total_cmp(b)).unwrap_or(&0.0);
    let sum: f32 = z.iter().map(|x| (x - top).exp()).sum::<f32>();
    for x in &mut z {
        *x = (*x - top).exp() / sum;
    }
    z
}

fn parse_questions(src: &str) -> Option<Vec<Question>> {
    let v: serde_json::Value = serde_json::from_str(src).ok()?;
    let mut out = Vec::new();
    for (_, q) in v.as_object()? {
        let qtype = match q["type"].as_str().unwrap_or("choice") {
            "score" => 1,
            "noul" => 2,
            _ => 0,
        };
        let options: Vec<String> = q["criteria"]
            .as_array()?
            .iter()
            .map(|c| match c {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect();
        if options.len() < 2 {
            continue;
        }
        out.push(Question {
            qtype,
            instructions: q["instructions"].as_str().unwrap_or("").to_string(),
            options,
        });
    }
    Some(out)
}

/// One phrase → one decision: all questions ride a single batched session
/// run (§7), and the FIRST question is the action.
fn decide(model: &mut Model, state: &str) -> Option<Decision> {
    let mut rows: Vec<Vec<i64>> = Vec::new();
    let mut markers: Vec<Vec<usize>> = Vec::new();
    for q in &model.questions {
        let (row, mk) = build_sequence(
            q,
            model.ids,
            &model.tok,
            state,
            model.max_len,
            model.head_max_len,
        );
        rows.push(row);
        markers.push(mk);
    }
    let n = rows.len();
    let seq_len = rows.iter().map(|r| r.len()).max()?;
    let kcols = markers.iter().map(|m| m.len()).max()?.max(2);

    let mut ids: Vec<i64> = Vec::with_capacity(n * seq_len);
    let mut att: Vec<i64> = Vec::with_capacity(n * seq_len);
    for row in &rows {
        ids.extend_from_slice(row);
        ids.extend(std::iter::repeat(model.ids.pad).take(seq_len - row.len()));
        att.extend(std::iter::repeat(1).take(row.len()));
        att.extend(std::iter::repeat(0).take(seq_len - row.len()));
    }
    let mut mpos = vec![0i64; n * kcols];
    let mut mmask = vec![false; n * kcols];
    let mut qtypes = vec![0i64; n];
    for (r, mk) in markers.iter().enumerate() {
        for (k, &pos) in mk.iter().enumerate() {
            mpos[r * kcols + k] = pos as i64;
            mmask[r * kcols + k] = true;
        }
        qtypes[r] = model.questions[r].qtype;
    }

    use ort::value::Tensor;
    let input_ids = Tensor::from_array((vec![n, seq_len], ids))
        .map_err(|e| log::warn!("laya: input_ids tensor: {e}"))
        .ok()?;
    let attention_mask = Tensor::from_array((vec![n, seq_len], att))
        .map_err(|e| log::warn!("laya: attention_mask tensor: {e}"))
        .ok()?;
    let marker_pos = Tensor::from_array((vec![n, kcols], mpos))
        .map_err(|e| log::warn!("laya: marker_pos tensor: {e}"))
        .ok()?;
    let marker_mask = Tensor::from_array((vec![n, kcols], mmask))
        .map_err(|e| log::warn!("laya: marker_mask tensor: {e}"))
        .ok()?;
    let qtype = Tensor::from_array((vec![n], qtypes))
        .map_err(|e| log::warn!("laya: qtype tensor: {e}"))
        .ok()?;
    let inputs = ort::inputs![
        "input_ids" => input_ids,
        "attention_mask" => attention_mask,
        "marker_pos" => marker_pos,
        "marker_mask" => marker_mask,
        "qtype" => qtype
    ];
    let outputs = model
        .session
        .run(inputs)
        .map_err(|e| log::warn!("laya: session run: {e}"))
        .ok()?;
    let Some(out) = outputs.get("logits") else {
        log::warn!("laya: no 'logits' output; names: {:?}", outputs.keys().collect::<Vec<_>>());
        return None;
    };
    let (_, logits) = out
        .try_extract_tensor::<f32>()
        .map_err(|e| log::warn!("laya: logits extract: {e}"))
        .ok()?;
    // The action question's row: softmax over its k options, best label wins.
    let q = model.questions.first()?;
    let k = markers.first()?.len();
    if k * n > logits.len() {
        log::warn!("laya: logits too small: {} for {n}x{k}", logits.len());
        return None;
    }
    let scores: Vec<f32> = (0..k).map(|j| logits[j]).collect();
    let probs = softmax(&scores, model.temperature[q.qtype.clamp(0, 2) as usize]);
    let best = probs
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?
        .0;
    Some(Decision {
        action: q.options[best].clone(),
        confidence: probs[best],
    })
}

/// ~714 MB peak resident for the 421 MB int8 checkpoint (measured) —
/// unloaded after this much idle time so a quiet Arc gets its memory back;
/// the next ask pays the ~3.4 s load again on the worker thread.
const IDLE_UNLOAD: std::time::Duration = std::time::Duration::from_secs(120);

fn run(rx: &std::sync::mpsc::Receiver<String>, shared: &Arc<Mutex<LayaState>>) {
    use std::sync::mpsc::RecvTimeoutError;
    let Some(dir) = model_dir() else {
        log::warn!("laya: no model found (ARC_LAYA_DIR / models/laya)");
        return;
    };
    // Load-on-demand: nothing resident before the first spoken command; the
    // worker keeps ~906 MB while active, then frees it again after idle.
    let mut model: Option<Model> = None;
    let mut last_use = std::time::Instant::now();
    loop {
        let phrase = match rx.recv_timeout(if model.is_some() { IDLE_UNLOAD.min(std::time::Duration::from_millis(1000)) } else { std::time::Duration::from_secs(1) }) {
            Ok(p) => Some(p),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match phrase {
            Some(phrase) => {
                last_use = std::time::Instant::now();
                if model.is_none() {
                    let t_load = std::time::Instant::now();
                    model = load(&dir);
                    if model.is_some() {
                        log::info!("laya: ready {} in {}ms", dir.display(), t_load.elapsed().as_millis());
                    } else {
                        log::warn!("laya: could not load {} (onnx + questions.json + tokenizer)", dir.display());
                    }
                }
                let t0 = std::time::Instant::now();
                if let Some(m) = model.as_mut() {
                    if let Some(d) = decide(m, &phrase) {
                        log::info!("laya: decided {} ({:.4}) in {}ms", d.action, d.confidence, t0.elapsed().as_millis());
                        shared.lock().unwrap().decision = Some(d);
                    }
                }
            }
            None => {
                // One second after the unload deadline drops the whole
                // model; the next ask pays the load again.
                if let Some(m) = model.take() {
                    if last_use.elapsed() > IDLE_UNLOAD {
                        drop(m);
                        log::info!("laya: unloaded (idle {}s)", IDLE_UNLOAD.as_secs());
                    } else {
                        model = Some(m);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Golden markup check against the reference inference.npz the contract
    /// was measured from; skipped silently when the checkpoint is absent.
    #[test]
    fn home_checkpoint_markup_matches_the_reference() {
        let Some(dir) = model_dir() else { return };
        let model = load(&dir).expect("checkpoint dir found but failed to load");
        let action = &model.questions[0];
        let (row, markers) = build_sequence(
            action,
            model.ids,
            &model.tok,
            "turn off the kitchen lights",
            model.max_len,
            model.head_max_len,
        );
        assert_eq!(row.len(), 59, "seq_len must match inference.npz");
        assert_eq!(
            markers,
            vec![8, 14, 20, 24, 28, 32, 37, 42, 46, 50],
            "option markers must match inference.npz"
        );
        assert_eq!(row[0], model.ids.cls);
        assert_eq!(row[row.len() - 1], model.ids.sep);
    }

    #[test]
    fn temperature_divides_logits_before_softmax() {
        let p = softmax(&[1.0, 2.0, 3.0], 1.0);
        let q = softmax(&[1.0, 2.0, 3.0], 2.0);
        assert!(p[2] > q[2], "cooler temperature sharpens the spike");
        let sum: f32 = p.iter().sum();
        assert!((sum - 1.0).abs() < 1e-5);
        assert!(softmax(&[0.0, 0.0], 1.0).iter().all(|v| (v - 0.5).abs() < 1e-5));
    }
}
