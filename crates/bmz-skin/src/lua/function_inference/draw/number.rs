use super::*;

pub(in crate::lua) fn infer_main_state_number_ref(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Option<i32> {
    main_state_probe.lock().ok()?.begin_number_call_recording(1);
    let _ = function.call::<Value>(());
    let ref_id = {
        let mut probe = main_state_probe.lock().ok()?;
        let id = single_number_call(&probe.number_calls);
        probe.end_recording();
        id?
    };
    for n in [-1, 0, 1, 5, 37, 1000, 1_000_000] {
        if call_number_expr_with_values(function, main_state_probe, BTreeMap::from([(ref_id, n)]))?
            != i64::from(n)
        {
            return None;
        }
    }
    Some(ref_id)
}

pub(in crate::lua) fn infer_main_state_number_expr(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
) -> Option<String> {
    {
        main_state_probe.lock().ok()?.begin_number_call_recording(0);
    }
    let _ = function.call::<Value>(()).ok();
    let calls = {
        let mut probe = main_state_probe.lock().ok()?;
        let calls = probe.number_calls.clone();
        probe.end_recording();
        calls
    };
    let mut refs = calls;
    refs.sort_unstable();
    refs.dedup();
    if refs.is_empty() || refs.len() > 12 {
        return None;
    }
    let zeros = refs.iter().map(|&id| (id, 0)).collect::<BTreeMap<_, _>>();
    let baseline = call_number_expr_with_values(function, main_state_probe, zeros.clone())?;
    let mut terms = Vec::new();
    for &ref_id in &refs {
        let value = call_number_expr_with_values(function, main_state_probe, {
            let mut sample = zeros.clone();
            sample.insert(ref_id, 1);
            sample
        })?;
        let coefficient = value.checked_sub(baseline)?;
        if coefficient != 0 {
            terms.push((ref_id, coefficient));
        }
    }
    if terms.is_empty() {
        return None;
    }
    // Values at zero and one only establish a candidate, not linearity.
    // Rank boundaries and rounded ratios can agree at those points while
    // diverging during play. Validate individual and combined inputs before
    // replacing the callback, retaining zero-coefficient refs in the probes.
    for sample in [-1, 2, 5, 37, 1000] {
        for varied_ref in refs.iter().map(Some).chain(std::iter::once(None)) {
            let values = refs
                .iter()
                .map(|&ref_id| {
                    let value = if varied_ref.is_none_or(|id| *id == ref_id) { sample } else { 0 };
                    (ref_id, value)
                })
                .collect::<BTreeMap<_, _>>();
            let expected = terms.iter().try_fold(baseline, |sum, (ref_id, coefficient)| {
                sum.checked_add(coefficient.checked_mul(i64::from(values[ref_id]))?)
            })?;
            if call_number_expr_with_values(function, main_state_probe, values)? != expected {
                return None;
            }
        }
    }
    Some(format_number_expr(baseline, &terms))
}

pub(in crate::lua) fn call_number_expr_with_values(
    function: &Function,
    main_state_probe: &Arc<Mutex<MainStateProbe>>,
    values: BTreeMap<i32, i32>,
) -> Option<i64> {
    {
        main_state_probe.lock().ok()?.begin_number_recording_with_values(values);
    }
    let result = function.call::<Value>(()).ok();
    main_state_probe.lock().ok()?.finish_sample()?;
    match result? {
        Value::Integer(value) => Some(value),
        Value::Number(value) if value.is_finite() && value.fract() == 0.0 => Some(value as i64),
        _ => None,
    }
}

pub(in crate::lua) fn format_number_expr(constant: i64, terms: &[(i32, i64)]) -> String {
    let mut parts = Vec::new();
    if constant != 0 {
        parts.push(constant.to_string());
    }
    for (ref_id, coefficient) in terms {
        let sign = if *coefficient < 0 { "-" } else { "+" };
        let magnitude = coefficient.unsigned_abs();
        let term = if magnitude == 1 {
            format!("number({ref_id})")
        } else {
            format!("{magnitude}*number({ref_id})")
        };
        if parts.is_empty() {
            parts.push(if *coefficient < 0 { format!("-{term}") } else { term });
        } else {
            parts.push(format!("{sign} {term}"));
        }
    }
    parts.join(" ")
}
