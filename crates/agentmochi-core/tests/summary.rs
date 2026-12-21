//! 摘要纯函数离线测试：阈值、格式化、排序、折叠与预留输入。

use agentmochi_core::{
    model::Provider,
    summary::{
        AUTH_REQUIRED_TEXT, AccountObservation, CarouselClock, Cell, DataState, GUIDE_MARK,
        Preferences, QUIET_DOT_MARK, Summary, SummaryInput, SummaryMode, Tone, Urgency, Value,
        format_amount, format_percent, provider_mark, reorder_pins, summarize,
        summarize_with_context, summarize_with_risk_at, tone_for_percent, urgency_for_percent,
    },
};
use rust_decimal::Decimal;
use std::{collections::BTreeMap, str::FromStr};

fn dec(raw: &str) -> Decimal {
    Decimal::from_str(raw).unwrap()
}

fn percent(provider: Provider, account_id: u64, remaining: &str) -> AccountObservation {
    AccountObservation {
        provider,
        account_id,
        state: DataState::Ok,
        values: vec![Value::Percent(dec(remaining))],
        last_success_unix: Some(1_000),
    }
}

fn unknown(provider: Provider, account_id: u64) -> AccountObservation {
    AccountObservation {
        provider,
        account_id,
        state: DataState::Unknown,
        values: vec![Value::Missing],
        last_success_unix: None,
    }
}

fn summarize_accounts(accounts: Vec<AccountObservation>, prefs: &Preferences) -> Summary {
    summarize(
        &SummaryInput {
            accounts,
            active: Vec::new(),
        },
        prefs,
    )
}

fn summarize_at(
    accounts: Vec<AccountObservation>,
    prefs: &Preferences,
    active: Vec<Provider>,
    now: i64,
) -> Summary {
    summarize_with_risk_at(
        &SummaryInput { accounts, active },
        prefs,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        now,
    )
}

fn prefs(slots: u8, pins: &[Provider]) -> Preferences {
    Preferences {
        slots,
        pins: pins.to_vec(),
        ..Preferences::default()
    }
}

#[test]
fn thresholds_match_inclusive_boundaries() {
    assert_eq!(urgency_for_percent(dec("21")), Urgency::Normal);
    assert_eq!(urgency_for_percent(dec("20.01")), Urgency::Normal);
    assert_eq!(urgency_for_percent(dec("20")), Urgency::Warning);
    assert_eq!(urgency_for_percent(dec("5.01")), Urgency::Warning);
    assert_eq!(urgency_for_percent(dec("5")), Urgency::Emergency);
    assert_eq!(urgency_for_percent(dec("0.1")), Urgency::Emergency);
    assert_eq!(urgency_for_percent(dec("0")), Urgency::Exhausted);
    assert_eq!(urgency_for_percent(dec("-1")), Urgency::Exhausted);
    assert!(Urgency::Exhausted.is_urgent());
    assert!(Urgency::Emergency.is_urgent());
    assert!(Urgency::Warning.is_urgent());
    assert!(!Urgency::Normal.is_urgent());

    assert_eq!(tone_for_percent(dec("100")), Tone::Green);
    assert_eq!(tone_for_percent(dec("50.01")), Tone::Green);
    assert_eq!(tone_for_percent(dec("50")), Tone::Yellow);
    assert_eq!(tone_for_percent(dec("20")), Tone::Yellow);
    assert_eq!(tone_for_percent(dec("19.99")), Tone::Red);
    assert_eq!(tone_for_percent(dec("0")), Tone::Red);

    assert_eq!(format_percent(dec("100")), (100, "100%".to_owned()));
    assert_eq!(format_percent(dec("99.6")), (100, "100%".to_owned()));
    assert_eq!(format_percent(dec("19.5")), (20, "20%".to_owned()));
    assert_eq!(format_percent(dec("0.4")), (1, "<1%".to_owned()));
    assert_eq!(format_percent(dec("0.99")), (1, "<1%".to_owned()));
    assert_eq!(format_percent(dec("1")), (1, "1%".to_owned()));
    assert_eq!(format_percent(dec("0")), (0, "0%".to_owned()));
    assert_eq!(format_percent(dec("-1")), (0, "0%".to_owned()));
}

#[test]
fn twenty_percent_stays_yellow_with_urgent_symbol() {
    let summary = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "21"),
            percent(Provider::Kimi, 2, "20"),
            percent(Provider::Glm, 3, "5"),
            percent(Provider::Openrouter, 4, "0"),
        ],
        &Preferences::default(),
    );
    assert_eq!(
        summary.cells,
        vec![
            Cell {
                mark: "!".to_owned(),
                text: "3 个告急".to_owned(),
                percent: None,
                tone: Tone::Red,
            },
            Cell {
                mark: "DS".to_owned(),
                text: "21%".to_owned(),
                percent: Some(21),
                tone: Tone::Yellow,
            },
        ]
    );

    let warning = summarize_accounts(
        vec![percent(Provider::Kimi, 2, "20")],
        &Preferences::default(),
    );
    assert_eq!(
        warning.cells,
        vec![Cell {
            mark: "KM".to_owned(),
            text: "!20%".to_owned(),
            percent: Some(20),
            tone: Tone::Yellow,
        }]
    );

    let exhausted = summarize_accounts(
        vec![percent(Provider::Openrouter, 4, "0")],
        &Preferences::default(),
    );
    assert_eq!(
        exhausted.cells,
        vec![Cell {
            mark: "OR".to_owned(),
            text: "!0%".to_owned(),
            percent: Some(0),
            tone: Tone::Red,
        }]
    );
}

#[test]
fn amounts_use_two_significant_digits_and_currency_symbols() {
    assert_eq!(format_amount("CNY", dec("23.456")), "¥23");
    assert_eq!(format_amount("USD", dec("4.26")), "$4.3");
    assert_eq!(format_amount("USD", dec("4.2")), "$4.2");
    assert_eq!(format_amount("CNY", dec("2345")), "¥2300");
    assert_eq!(format_amount("CNY", dec("99.9")), "¥100");
    assert_eq!(format_amount("CNY", dec("999.9")), "¥1000");
    assert_eq!(format_amount("USD", dec("0.0423")), "$0.042");
    assert_eq!(format_amount("USD", dec("0.4")), "$0.4");
    assert_eq!(format_amount("USD", dec("0")), "$0");
    assert_eq!(format_amount("CNY", dec("-2.5")), "-¥2.5");
    assert_eq!(format_amount("EUR", dec("12.3")), "EUR 12");
    assert_eq!(format_amount("USD", Decimal::new(4, 3)), "$0.004");
    assert_eq!(format_amount("USD", Decimal::new(1, 4)), "$0.0001");
    assert_eq!(format_amount("USD", Decimal::new(42, 5)), "$0.00042");
    assert_eq!(format_amount("USD", Decimal::new(42, 6)), "$4.2e-5");
}

#[test]
fn extreme_amounts_format_without_overflow() {
    assert_eq!(format_amount("USD", Decimal::MAX), "$7.9e28");
    assert_eq!(format_amount("CNY", Decimal::MIN), "-¥7.9e28");
    assert_eq!(format_amount("USD", Decimal::new(1, 28)), "$1e-28");
    assert_eq!(format_amount("USD", Decimal::new(-1, 28)), "-$1e-28");
    assert_eq!(format_amount("USD", Decimal::new(95, 1)), "$9.5");

    let summary = summarize_accounts(
        vec![AccountObservation {
            provider: Provider::Deepseek,
            account_id: 1,
            state: DataState::Ok,
            values: vec![Value::Amount {
                currency: "USD".to_owned(),
                amount: Decimal::MAX,
            }],
            last_success_unix: Some(10),
        }],
        &Preferences::default(),
    );
    assert_eq!(summary.cells[0].text, "$7.9e28");
    assert_eq!(summary.cells[0].tone, Tone::Green);
}

#[test]
fn tiny_positive_is_under_one_percent_not_exhausted() {
    let prefs = Preferences::default();
    let summary = summarize_accounts(vec![percent(Provider::Deepseek, 1, "0.4")], &prefs);
    assert_eq!(
        summary.cells,
        vec![Cell {
            mark: "DS".to_owned(),
            text: "!<1%".to_owned(),
            percent: Some(1),
            tone: Tone::Red,
        }]
    );
    assert_eq!(summary.folded, 0);
    assert!(summary.visible);
}

#[test]
fn most_severe_metric_and_same_service_dedup() {
    let prefs = Preferences::default();
    let mut deepseek = percent(Provider::Deepseek, 1, "90");
    deepseek.values = vec![Value::Percent(dec("90")), Value::Percent(dec("15"))];
    let summary = summarize_accounts(vec![deepseek, percent(Provider::Deepseek, 2, "70")], &prefs);
    // 同服务只保留最严重的一个账号与最严重的指标，不重复计数。
    assert_eq!(
        summary.cells,
        vec![Cell {
            mark: "DS".to_owned(),
            text: "!15%".to_owned(),
            percent: Some(15),
            tone: Tone::Red,
        }]
    );
    assert_eq!(summary.folded, 0);
}

#[test]
fn urgent_accounts_merge_by_account_count_and_fold_services() {
    let prefs = Preferences::default();
    let summary = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "10"),
            percent(Provider::Deepseek, 2, "8"),
            percent(Provider::Kimi, 3, "15"),
            percent(Provider::Glm, 4, "80"),
            percent(Provider::Openrouter, 5, "60"),
            percent(Provider::Codex, 6, "70"),
        ],
        &prefs,
    );
    assert_eq!(
        summary.cells,
        vec![
            Cell {
                mark: "!".to_owned(),
                text: "3 个告急".to_owned(),
                percent: None,
                tone: Tone::Red,
            },
            Cell {
                mark: "OR".to_owned(),
                text: "60%".to_owned(),
                percent: Some(60),
                tone: Tone::Green,
            },
            Cell {
                mark: "CX".to_owned(),
                text: "70%".to_owned(),
                percent: Some(70),
                tone: Tone::Green,
            },
        ]
    );
    // 折叠只计未露出的服务数，不按账号计。
    assert_eq!(summary.folded, 1);
}

#[test]
fn pins_are_restored_after_urgent_recovers() {
    let pins = [Provider::Deepseek, Provider::Kimi];
    let urgent = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Codex, 3, "10"),
        ],
        &prefs(2, &pins),
    );
    assert_eq!(
        urgent.cells,
        vec![
            Cell {
                mark: "CX".to_owned(),
                text: "!10%".to_owned(),
                percent: Some(10),
                tone: Tone::Red,
            },
            Cell {
                mark: "DS".to_owned(),
                text: "80%".to_owned(),
                percent: Some(80),
                tone: Tone::Green,
            },
        ]
    );
    assert_eq!(urgent.folded, 1);

    let recovered = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Codex, 3, "90"),
        ],
        &prefs(2, &pins),
    );
    assert_eq!(
        recovered
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("DS", "80%"), ("KM", "70%")]
    );
    assert_eq!(recovered.folded, 1);
}

#[test]
fn three_slots_keep_both_pins_and_urgent_cell() {
    let pins = [Provider::Deepseek, Provider::Kimi];
    let summary = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Codex, 3, "10"),
        ],
        &prefs(3, &pins),
    );
    assert_eq!(
        summary
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("CX", "!10%"), ("DS", "80%"), ("KM", "70%")]
    );
    assert_eq!(summary.folded, 0);
}

#[test]
fn urgent_off_does_not_reorder_normal_services_by_urgency() {
    let mut off = prefs(2, &[]);
    off.urgent_first = false;
    let accounts = vec![
        percent(Provider::Deepseek, 1, "80"),
        percent(Provider::Kimi, 2, "70"),
        percent(Provider::Openrouter, 3, "10"),
    ];
    let summary = summarize_accounts(accounts.clone(), &off);
    assert_eq!(
        summary
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("DS", "80%"), ("KM", "70%")]
    );
    assert_eq!(summary.folded, 1);

    // 关闭抢位后不插入合并告急格；告急服务按模式顺序落在后面。
    let off_three = Preferences {
        urgent_first: false,
        ..Preferences::default()
    };
    let summary = summarize_accounts(accounts, &off_three);
    assert_eq!(
        summary
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("DS", "80%"), ("KM", "70%"), ("OR", "!10%")]
    );
    assert_eq!(summary.folded, 0);

    // 开启抢位时同一组输入把告急项放到首格。
    let on = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Openrouter, 3, "10"),
        ],
        &Preferences::default(),
    );
    assert_eq!(
        on.cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("OR", "!10%"), ("KM", "70%"), ("DS", "80%")]
    );
}

#[test]
fn unknown_and_stale_fill_leftover_slots_after_available_services() {
    let mut stale = percent(Provider::Glm, 3, "60");
    stale.state = DataState::Stale;
    let accounts = vec![
        unknown(Provider::Deepseek, 1),
        stale,
        percent(Provider::Openrouter, 4, "40"),
    ];

    let three = summarize_accounts(accounts.clone(), &Preferences::default());
    assert_eq!(
        three
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str(), cell.tone))
            .collect::<Vec<_>>(),
        vec![
            ("OR", "40%", Tone::Yellow),
            ("GL", "60%?", Tone::Gray),
            ("DS", "未知", Tone::Gray),
        ]
    );
    assert_eq!(three.folded, 0);

    let two = summarize_accounts(accounts, &prefs(2, &[]));
    assert_eq!(
        two.cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["OR", "GL"]
    );
    assert_eq!(two.folded, 1);

    // 置顶未知服务时仍按置顶顺序显示，且不抢可用服务的位置。
    let pinned = summarize_accounts(
        vec![
            unknown(Provider::Deepseek, 1),
            percent(Provider::Openrouter, 4, "40"),
        ],
        &prefs(2, &[Provider::Deepseek]),
    );
    assert_eq!(
        pinned
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("DS", "未知"), ("OR", "40%")]
    );
}

#[test]
fn first_missing_credential_is_unknown_but_auth_failure_after_success_is_urgent() {
    // 首次缺凭据：未知，不抢位，有空位时灰色补位。
    let first = summarize_accounts(
        vec![unknown(Provider::Deepseek, 1)],
        &Preferences::default(),
    );
    assert_eq!(
        first.cells,
        vec![Cell {
            mark: "DS".to_owned(),
            text: "未知".to_owned(),
            percent: None,
            tone: Tone::Gray,
        }]
    );

    // 曾成功后授权失效：紧急，只显示授权失效提示，不把旧读数当作当前值。
    let mut auth_failed = percent(Provider::Kimi, 2, "50");
    auth_failed.state = DataState::AuthFailed;
    let summary = summarize_accounts(
        vec![auth_failed.clone(), percent(Provider::Deepseek, 1, "80")],
        &Preferences::default(),
    );
    assert_eq!(
        summary.cells,
        vec![
            Cell {
                mark: "KM".to_owned(),
                text: AUTH_REQUIRED_TEXT.to_owned(),
                percent: None,
                tone: Tone::Red,
            },
            Cell {
                mark: "DS".to_owned(),
                text: "80%".to_owned(),
                percent: Some(80),
                tone: Tone::Green,
            },
        ]
    );

    // 曾成功后授权失效且无可用读数：红色紧急文案。
    let mut bare = unknown(Provider::Glm, 3);
    bare.state = DataState::AuthFailed;
    bare.last_success_unix = Some(500);
    let summary = summarize_accounts(vec![bare], &Preferences::default());
    assert_eq!(
        summary.cells,
        vec![Cell {
            mark: "GL".to_owned(),
            text: AUTH_REQUIRED_TEXT.to_owned(),
            percent: None,
            tone: Tone::Red,
        }]
    );

    // 两个授权失效账号合并计数。
    let mut other = unknown(Provider::Openrouter, 4);
    other.state = DataState::AuthFailed;
    let merged = summarize_accounts(vec![auth_failed.clone(), other], &Preferences::default());
    assert_eq!(merged.cells.len(), 1);
    assert_eq!(merged.cells[0].text, "2 个告急");
    assert_eq!(merged.cells[0].tone, Tone::Red);

    // 同服务内授权失效属紧急，优先于警告级读数，不显示旧读数。
    let off = Preferences {
        urgent_first: false,
        ..Preferences::default()
    };
    let mut same_service_auth = percent(Provider::Deepseek, 2, "50");
    same_service_auth.state = DataState::AuthFailed;
    let same_service = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "15"),
            same_service_auth,
            percent(Provider::Kimi, 3, "80"),
        ],
        &off,
    );
    assert_eq!(
        same_service
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str(), cell.tone))
            .collect::<Vec<_>>(),
        vec![("KM", "80%", Tone::Green), ("DS", "!授权失效", Tone::Red)]
    );
}

#[test]
fn ok_state_without_any_value_is_unknown() {
    let summary = summarize_accounts(
        vec![AccountObservation {
            provider: Provider::Glm,
            account_id: 1,
            state: DataState::Ok,
            values: vec![Value::Missing],
            last_success_unix: Some(10),
        }],
        &Preferences::default(),
    );
    assert_eq!(
        summary.cells,
        vec![Cell {
            mark: "GL".to_owned(),
            text: "未知".to_owned(),
            percent: None,
            tone: Tone::Gray,
        }]
    );
    assert_eq!(summary.folded, 0);
}

#[test]
fn non_positive_balance_is_urgent_and_positive_balance_is_green() {
    let prefs = Preferences::default();
    let zero = AccountObservation {
        provider: Provider::Deepseek,
        account_id: 1,
        state: DataState::Ok,
        values: vec![Value::Amount {
            currency: "CNY".to_owned(),
            amount: dec("0"),
        }],
        last_success_unix: Some(10),
    };
    let negative = AccountObservation {
        provider: Provider::Kimi,
        account_id: 2,
        state: DataState::Ok,
        values: vec![Value::Amount {
            currency: "CNY".to_owned(),
            amount: dec("-2.5"),
        }],
        last_success_unix: Some(10),
    };
    let positive = AccountObservation {
        provider: Provider::Openrouter,
        account_id: 3,
        state: DataState::Ok,
        values: vec![Value::Amount {
            currency: "USD".to_owned(),
            amount: dec("4.26"),
        }],
        last_success_unix: Some(10),
    };
    let summary = summarize_accounts(vec![zero, negative, positive], &prefs);
    assert_eq!(
        summary.cells,
        vec![
            Cell {
                mark: "!".to_owned(),
                text: "2 个告急".to_owned(),
                percent: None,
                tone: Tone::Red,
            },
            Cell {
                mark: "OR".to_owned(),
                text: "$4.3".to_owned(),
                percent: None,
                tone: Tone::Green,
            },
        ]
    );
}

#[test]
fn active_input_is_reserved_and_precedes_pins() {
    let input = SummaryInput {
        accounts: vec![
            percent(Provider::Deepseek, 1, "60"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Codex, 3, "80"),
            unknown(Provider::Glm, 4),
        ],
        active: vec![Provider::Kimi, Provider::Glm, Provider::Deepseek],
    };
    let summary = summarize(&input, &prefs(2, &[Provider::Codex]));
    assert_eq!(
        summary
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["KM", "DS"]
    );
    assert_eq!(summary.folded, 2);

    let summary = summarize(&input, &prefs(3, &[Provider::Codex]));
    assert_eq!(
        summary
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["KM", "DS", "CX"]
    );
    assert_eq!(summary.folded, 1);
}

#[test]
fn preferences_default_and_visibility_and_pin_limits() {
    let defaults = Preferences::default();
    assert!(defaults.visible);
    assert_eq!(defaults.slots, 3);
    assert!(defaults.urgent_first);
    assert!(defaults.pins.is_empty());

    let empty = summarize(&SummaryInput::default(), &defaults);
    assert!(empty.cells.is_empty());
    assert_eq!(empty.folded, 0);
    assert!(empty.visible);
    assert_eq!(
        Summary::default(),
        Summary {
            cells: Vec::new(),
            folded: 0,
            visible: false,
        }
    );

    let hidden = Preferences {
        visible: false,
        slots: 9,
        pins: vec![
            Provider::Deepseek,
            Provider::Deepseek,
            Provider::Kimi,
            Provider::Codex,
        ],
        ..Preferences::default()
    };
    let summary = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Codex, 3, "60"),
        ],
        &hidden,
    );
    assert!(!summary.visible);
    assert_eq!(
        summary
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM", "CX"]
    );
    assert_eq!(summary.folded, 0);
    assert_eq!(provider_mark(Provider::GithubCopilot), "GH");
    assert_eq!(
        reorder_pins(
            &[Provider::Deepseek, Provider::Kimi],
            Provider::Deepseek,
            Provider::Kimi
        ),
        Some(vec![Provider::Kimi, Provider::Deepseek])
    );
    assert_eq!(
        reorder_pins(&[Provider::Deepseek], Provider::Deepseek, Provider::Kimi),
        None
    );
}

#[test]
fn default_account_controls_normal_summary_but_other_accounts_still_alert() {
    let input = SummaryInput {
        accounts: vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Deepseek, 2, "60"),
        ],
        active: Vec::new(),
    };
    let defaults = BTreeMap::from([(Provider::Deepseek, 2)]);
    let summary = summarize_with_context(&input, &prefs(3, &[]), &defaults, &BTreeMap::new());
    assert_eq!(summary.cells[0].text, "60%");

    // 默认账号正常、另一账号告急时仍进入告急，不因默认账号而静默。
    let input = SummaryInput {
        accounts: vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Deepseek, 2, "3"),
        ],
        active: Vec::new(),
    };
    let labels = BTreeMap::from([(1, "个人".to_owned()), (2, "工作".to_owned())]);
    let summary = summarize_with_context(&input, &prefs(3, &[]), &defaults, &labels);
    assert_eq!(summary.cells[0].mark, "DS");
    assert_eq!(summary.cells[0].text, "!工作 3%");
    assert_eq!(summary.cells[0].tone, Tone::Red);

    // 两个账号都告急时仍按账号合并，默认账号不吞掉另一个告急。
    let input = SummaryInput {
        accounts: vec![
            percent(Provider::Deepseek, 1, "4"),
            percent(Provider::Deepseek, 2, "3"),
        ],
        active: Vec::new(),
    };
    let summary = summarize_with_context(&input, &prefs(3, &[]), &defaults, &labels);
    assert_eq!(summary.cells[0].mark, "!");
    assert_eq!(summary.cells[0].text, "2 个告急");
}

#[test]
fn smart_urgent_active_and_pins_restore_across_modes() {
    let pins = [Provider::Deepseek, Provider::Kimi];
    let mut prefs = prefs(2, &pins);
    prefs.mode = SummaryMode::Smart;
    let normal = || {
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
        ]
    };
    let urgent = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Codex, 3, "10"),
        ],
        &prefs,
    );
    assert_eq!(
        urgent
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str()))
            .collect::<Vec<_>>(),
        vec![("CX", "!10%"), ("DS", "80%")]
    );
    assert_eq!(urgent.folded, 1);

    let recovered = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Codex, 3, "90"),
        ],
        &prefs,
    );
    assert_eq!(
        recovered
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM"]
    );

    // 加入活跃 D：告急 C 与活跃 D 优先于置顶；关闭告急优先后恢复各模式原顺序。
    let with_active = vec![
        percent(Provider::Deepseek, 1, "80"),
        percent(Provider::Kimi, 2, "70"),
        percent(Provider::Codex, 3, "10"),
        percent(Provider::Glm, 4, "60"),
    ];
    let active = summarize_at(with_active.clone(), &prefs, vec![Provider::Glm], 1_000);
    assert_eq!(
        active
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["CX", "GL"]
    );
    let mut off = prefs.clone();
    off.urgent_first = false;
    let original = summarize_accounts(with_active.clone(), &off);
    assert_eq!(
        original
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM"]
    );

    // 固定模式按独立 2–4 家顺序显示，不受置顶两家限制，并支持四家。
    let mut fixed = Preferences {
        mode: SummaryMode::Fixed,
        fixed: vec![
            Provider::Deepseek,
            Provider::Kimi,
            Provider::Glm,
            Provider::Openrouter,
        ],
        slots: 2,
        ..Preferences::default()
    };
    let four = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Glm, 4, "60"),
            percent(Provider::Openrouter, 5, "50"),
        ],
        &fixed,
    );
    assert_eq!(
        four.cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM", "GL", "OR"]
    );
    assert_eq!(four.folded, 0);
    // 告急 C 临时替换最后一家固定服务，解除后恢复四家顺序。
    let fixed_urgent = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Glm, 4, "60"),
            percent(Provider::Openrouter, 5, "50"),
            percent(Provider::Codex, 3, "10"),
        ],
        &fixed,
    );
    assert_eq!(
        fixed_urgent
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["CX", "DS", "KM", "GL"]
    );
    assert_eq!(fixed_urgent.folded, 1);
    fixed.urgent_first = false;
    let fixed_off = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Glm, 4, "60"),
            percent(Provider::Openrouter, 5, "50"),
            percent(Provider::Codex, 3, "10"),
        ],
        &fixed,
    );
    assert_eq!(
        fixed_off
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM", "GL", "OR"]
    );
    let _ = normal();
}

#[test]
fn quiet_fixed_dot_matrix_handle_dot_guidance_and_unknown_values() {
    let mut quiet = Preferences {
        mode: SummaryMode::Quiet,
        ..Preferences::default()
    };
    let dot = summarize_accounts(vec![percent(Provider::Deepseek, 1, "80")], &quiet);
    assert_eq!(dot.cells.len(), 1);
    assert_eq!(dot.cells[0].mark, QUIET_DOT_MARK);
    assert_eq!(dot.folded, 0);

    let urgent = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Codex, 2, "10"),
        ],
        &quiet,
    );
    assert_eq!(urgent.cells[0].mark, "CX");
    assert_eq!(urgent.cells[0].text, "!10%");
    assert_eq!(urgent.folded, 0);
    let recovered = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Codex, 2, "90"),
        ],
        &quiet,
    );
    assert_eq!(recovered.cells[0].mark, QUIET_DOT_MARK);
    quiet.urgent_first = false;
    let urgent_off = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Codex, 2, "10"),
        ],
        &quiet,
    );
    assert_eq!(urgent_off.cells[0].mark, QUIET_DOT_MARK);

    // 固定模式候选不足给出明确引导。
    let empty_fixed = Preferences {
        mode: SummaryMode::Fixed,
        ..Preferences::default()
    };
    let guide = summarize_accounts(vec![percent(Provider::Deepseek, 1, "80")], &empty_fixed);
    assert_eq!(guide.cells[0].mark, GUIDE_MARK);
    assert!(guide.cells[0].text.contains("2–4"));
    let one_fixed = Preferences {
        mode: SummaryMode::Fixed,
        fixed: vec![Provider::Deepseek, Provider::Kimi],
        ..Preferences::default()
    };
    let one = summarize_accounts(vec![percent(Provider::Deepseek, 1, "80")], &one_fixed);
    assert_eq!(one.cells[0].mark, GUIDE_MARK);
    assert!(one.cells[0].text.contains("不足 2 家"));

    // 点阵：每家启用服务一个环，未知值不画比例也不画成耗尽。
    let dot_matrix = Preferences {
        mode: SummaryMode::DotMatrix,
        ..Preferences::default()
    };
    let mut stale = percent(Provider::Glm, 3, "40");
    stale.state = DataState::Stale;
    let matrix = summarize_accounts(
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "10"),
            unknown(Provider::Codex, 4),
            stale,
        ],
        &dot_matrix,
    );
    let merged = summarize_accounts(
        vec![
            percent(Provider::Kimi, 1, "10"),
            percent(Provider::Kimi, 2, "9"),
            percent(Provider::Deepseek, 3, "60"),
        ],
        &dot_matrix,
    );
    assert_eq!(merged.cells[0].mark, "!");
    assert_eq!(merged.cells[0].text, "2 个告急");
    assert_eq!(merged.cells.len(), 2);
    assert_eq!(matrix.cells.len(), 4);
    assert_eq!(matrix.folded, 0);
    let codex = matrix.cells.iter().find(|cell| cell.mark == "CX").unwrap();
    assert_eq!(codex.percent, None);
    assert_eq!(codex.tone, Tone::Gray);
    let glm = matrix.cells.iter().find(|cell| cell.mark == "GL").unwrap();
    assert_eq!(glm.percent, Some(40));
    assert_eq!(glm.tone, Tone::Gray);
}

#[test]
fn carousel_intervals_scope_pause_guidance_and_urgent_changes() {
    let mut prefs = Preferences {
        mode: SummaryMode::Carousel,
        slots: 2,
        pins: vec![Provider::Deepseek, Provider::Kimi],
        carousel_all: true,
        carousel_seconds: 10,
        ..Preferences::default()
    };
    for (seconds, ok) in [(2, false), (3, true), (10, true), (60, true), (61, false)] {
        prefs.carousel_seconds = seconds;
        assert_eq!(prefs.validate(), ok, "interval {seconds}");
    }
    prefs.carousel_seconds = 10;

    // 四个正常服务：每页两格，10 秒轮换。
    let accounts = || {
        vec![
            percent(Provider::Deepseek, 1, "80"),
            percent(Provider::Kimi, 2, "70"),
            percent(Provider::Glm, 3, "60"),
            percent(Provider::Openrouter, 4, "50"),
        ]
    };
    let first = summarize_at(accounts(), &prefs, Vec::new(), 0);
    assert_eq!(
        first
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM"]
    );
    let second = summarize_at(accounts(), &prefs, Vec::new(), 10);
    assert_eq!(
        second
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["GL", "OR"]
    );
    let same_page = summarize_at(accounts(), &prefs, Vec::new(), 19);
    assert_eq!(same_page.cells, second.cells);

    // 可注入时钟：悬停超过一个周期仍保持当前项，移开后重新计满间隔。
    let mut clock = CarouselClock::new();
    assert_eq!(clock.page(1_000, 10, 2), 0);
    assert_eq!(clock.page(1_010, 10, 2), 1);
    clock.pause();
    assert_eq!(clock.page(1_099, 10, 2), 1);
    clock.resume(1_100);
    assert_eq!(clock.page(1_109, 10, 2), 1);
    assert_eq!(clock.page(1_110, 10, 2), 0);

    // 默认仅置顶：无人置顶时给出可点击引导；只有一项时稳定显示。
    let mut pinned_only = prefs.clone();
    pinned_only.carousel_all = false;
    pinned_only.pins.clear();
    let guide = summarize_accounts(accounts(), &pinned_only);
    assert_eq!(guide.cells.len(), 1);
    assert_eq!(guide.cells[0].mark, GUIDE_MARK);
    assert!(guide.cells[0].text.contains("置顶"));

    pinned_only.pins = vec![Provider::Deepseek];
    let one = summarize_accounts(accounts(), &pinned_only);
    assert_eq!(one.cells.len(), 1);
    assert_eq!(one.cells[0].mark, "DS");

    // 告急期间：告急格固定，候选排除告急项，不重复展示；恢复后恢复轮播。
    let urgent = summarize_at(
        {
            let mut list = accounts();
            list.push(percent(Provider::Codex, 5, "10"));
            list
        },
        &prefs,
        Vec::new(),
        10,
    );
    assert_eq!(urgent.cells[0].mark, "CX");
    assert!(urgent.cells[1..].iter().all(|cell| cell.mark != "CX"));
    assert_eq!(urgent.cells.len(), 2);

    // 全部告急且关闭告急优先：不崩溃，给出状态引导。
    let all_urgent = vec![
        percent(Provider::Deepseek, 1, "10"),
        percent(Provider::Kimi, 2, "10"),
    ];
    let mut off = prefs.clone();
    off.urgent_first = false;
    let all_urgent_summary = summarize_accounts(all_urgent, &off);
    assert_eq!(all_urgent_summary.cells.len(), 1);
    assert_eq!(all_urgent_summary.cells[0].mark, GUIDE_MARK);

    // 动态增删：候选从 4 变 1 再变 0 不崩溃。
    let one_left = summarize_at(
        vec![percent(Provider::Deepseek, 1, "80")],
        &prefs,
        Vec::new(),
        10,
    );
    assert_eq!(one_left.cells.len(), 1);
    let none = summarize_at(Vec::new(), &prefs, Vec::new(), 10);
    assert!(none.cells.is_empty());
}

#[test]
fn active_mode_recent_order_max_two_and_falls_back_to_smart() {
    let mut prefs = Preferences {
        mode: SummaryMode::Active,
        slots: 3,
        pins: vec![Provider::Deepseek, Provider::Kimi],
        ..Preferences::default()
    };
    let accounts = vec![
        percent(Provider::Deepseek, 1, "80"),
        percent(Provider::Kimi, 2, "70"),
        percent(Provider::Glm, 3, "60"),
        percent(Provider::Openrouter, 4, "50"),
    ];
    // 活跃顺序由核心输入给出（已按最近时间排序并去重），最多两家。
    let active = summarize_at(
        accounts.clone(),
        &prefs,
        vec![Provider::Glm, Provider::Openrouter, Provider::Deepseek],
        1_000,
    );
    assert_eq!(
        active
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["GL", "OR"]
    );
    // 无有效活动时回落智能排序（置顶优先，最多两家）。
    let fallback = summarize_at(accounts.clone(), &prefs, Vec::new(), 1_000);
    assert_eq!(
        fallback
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM"]
    );
    // 告急优先仍预留告急格。
    let urgent = summarize_at(
        {
            let mut list = accounts;
            list.push(percent(Provider::Codex, 5, "10"));
            list
        },
        &prefs,
        vec![Provider::Glm],
        1_000,
    );
    assert_eq!(
        urgent
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["CX", "GL"]
    );
    prefs.urgent_first = false;
    assert!(prefs.validate());
}
