//! Spending rules: when to ask first, and when to stop.

use serde::{Deserialize, Serialize};

use crate::cost::{Cost, amount};
use crate::settings::BudgetSettings;

/// What has been spent so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spent {
    pub today: Cost,
    pub session: Cost,
    /// Since the start of the budget month (see `BudgetSettings::month_start_day`).
    pub month: Cost,
}

/// The verdict on a planned spend.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum BudgetCheck {
    Allowed,
    /// Above the confirmation threshold: ask the user (or pass `confirm: true`).
    NeedsConfirmation {
        reason: String,
    },
    /// Over a hard limit: refuse.
    Blocked {
        reason: String,
    },
    /// Over the monthly limit: refuse, unless the user says "this time anyway" in the window.
    OverMonthlyLimit {
        reason: String,
    },
}

/// Shares of the monthly limit that warn once each month: 75 %, 90 %, and 100 % (reached).
pub const MONTH_WARNINGS: [u8; 3] = [75, 90, 100];

/// How much of the monthly limit is used, 0..: the larger share of credits and gems. `None`
/// without a monthly limit.
pub fn month_share(settings: &BudgetSettings, month: Cost) -> Option<f64> {
    let share = |limit: Option<f64>, used: f64| {
        limit.map(|limit| {
            if limit > 0.0 {
                used / limit
            } else if used > 0.0 {
                f64::INFINITY
            } else {
                1.0
            }
        })
    };
    match (share(settings.monthly_credits, month.credits), share(settings.monthly_gems, month.gems)) {
        (Some(credits), Some(gems)) => Some(credits.max(gems)),
        (one, other) => one.or(other),
    }
}

/// The highest of [`MONTH_WARNINGS`] that `share` has reached, if any.
pub fn month_warning(share: f64) -> Option<u8> {
    MONTH_WARNINGS.iter().rev().copied().find(|level| share + 1e-9 >= f64::from(*level) / 100.0)
}

/// Checks a planned spend of `cost` against the limits.
pub fn check(settings: &BudgetSettings, spent: Spent, cost: Cost) -> BudgetCheck {
    let limits = [
        (settings.daily_credits, spent.today.credits, cost.credits, "today's credit limit"),
        (settings.daily_gems, spent.today.gems, cost.gems, "today's gem limit"),
        (settings.session_credits, spent.session.credits, cost.credits, "this session's credit limit"),
        (settings.session_gems, spent.session.gems, cost.gems, "this session's gem limit"),
    ];
    for (limit, used, planned, name) in limits {
        if let Some(limit) = limit
            && planned > 0.0
            && used + planned > limit + 1e-9
        {
            return BudgetCheck::Blocked {
                reason: format!(
                    "This would exceed {name} ({} of {} used, {} more needed). Raise it in Settings → Costs.",
                    amount(used),
                    amount(limit),
                    amount(planned)
                ),
            };
        }
    }
    let monthly =
        [(settings.monthly_credits, spent.month.credits, cost.credits, "credits"), (settings.monthly_gems, spent.month.gems, cost.gems, "gems")];
    for (limit, used, planned, unit) in monthly {
        if let Some(limit) = limit
            && planned > 0.0
            && used + planned > limit + 1e-9
        {
            return BudgetCheck::OverMonthlyLimit {
                reason: format!(
                    "This would pass this month's limit of {} {unit}: {} used, {} more needed.",
                    amount(limit),
                    amount(used),
                    amount(planned)
                ),
            };
        }
    }
    let ask_credits = settings.confirm_above_credits > 0.0 && cost.credits > settings.confirm_above_credits + 1e-9;
    let ask_gems = settings.confirm_above_gems > 0.0 && cost.gems > settings.confirm_above_gems + 1e-9;
    if ask_credits || ask_gems {
        return BudgetCheck::NeedsConfirmation { reason: format!("This will cost {}.", cost.describe()) };
    }
    BudgetCheck::Allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hard_limit_blocks_before_the_threshold_asks() {
        let settings = BudgetSettings { confirm_above_credits: 5.0, daily_credits: Some(10.0), ..Default::default() };
        let spent = Spent { today: Cost::credits(8.0), session: Cost::credits(8.0), month: Cost::credits(8.0) };
        assert!(matches!(check(&settings, spent, Cost::credits(3.0)), BudgetCheck::Blocked { .. }));
        assert!(matches!(check(&settings, Spent::default(), Cost::credits(6.0)), BudgetCheck::NeedsConfirmation { .. }));
        assert_eq!(check(&settings, Spent::default(), Cost::credits(5.0)), BudgetCheck::Allowed);
    }

    #[test]
    fn the_monthly_limit_stops_before_the_threshold_asks_and_a_free_request_passes() {
        let settings = BudgetSettings { confirm_above_credits: 5.0, monthly_credits: Some(100.0), ..Default::default() };
        let month = |credits| Spent { month: Cost::credits(credits), ..Spent::default() };
        assert!(
            matches!(check(&settings, month(98.0), Cost::credits(6.0)), BudgetCheck::OverMonthlyLimit { .. }),
            "over: the limit wins over asking"
        );
        assert!(matches!(check(&settings, month(90.0), Cost::credits(6.0)), BudgetCheck::NeedsConfirmation { .. }), "under: the usual question");
        assert_eq!(check(&settings, month(100.0), Cost::credits(0.0)), BudgetCheck::Allowed, "nothing to pay passes even at the limit");
        // A hard daily limit is stricter than the monthly one: no override for it.
        let daily = BudgetSettings { daily_credits: Some(1.0), ..settings };
        assert!(matches!(check(&daily, month(98.0), Cost::credits(6.0)), BudgetCheck::Blocked { .. }));
    }

    #[test]
    fn month_warnings_come_at_75_90_and_100_percent_of_the_larger_share() {
        let settings = BudgetSettings { monthly_credits: Some(200.0), monthly_gems: Some(10.0), ..Default::default() };
        assert_eq!(month_share(&BudgetSettings::default(), Cost::credits(5.0)), None, "no limit, no share");
        let level = |credits: f64, gems: f64| month_share(&settings, Cost { credits, gems }).and_then(month_warning);
        assert_eq!(level(100.0, 0.0), None);
        assert_eq!(level(150.0, 0.0), Some(75));
        assert_eq!(level(10.0, 9.0), Some(90), "the gems are nearer their limit");
        assert_eq!(level(200.0, 0.0), Some(100));
        assert_eq!(level(260.0, 0.0), Some(100));
    }

    #[test]
    fn gems_and_credits_are_judged_separately() {
        let settings = BudgetSettings { confirm_above_credits: 100.0, confirm_above_gems: 50.0, daily_gems: Some(0.0), ..Default::default() };
        // A credit job is not stopped by a zero gem limit.
        assert_eq!(check(&settings, Spent::default(), Cost::credits(3.0)), BudgetCheck::Allowed);
        assert!(matches!(check(&settings, Spent::default(), Cost::gems(10.0)), BudgetCheck::Blocked { .. }));
    }
}
