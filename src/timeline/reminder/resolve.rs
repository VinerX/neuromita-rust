use super::projection::ReminderProjection;
use crate::{
    identity::CharacterId,
    reminder_contract::{
        DeliveryState, DueSpec, LocalTimePolicy, ReminderChange, ReminderError, ReminderKind,
        ReminderRequest, ReminderToolCommand, ReminderToolReply, RepeatRule, TimeZoneId,
        UpdateReminder, UtcInstant, parse_friendly_due, parse_structured_due,
    },
};
use std::time::Duration;

pub(crate) fn resolve_requests(
    projection: &mut ReminderProjection,
    character: CharacterId,
    requests: &[ReminderRequest],
    now: UtcInstant,
    zone: &TimeZoneId,
    policy: LocalTimePolicy,
) -> Result<(Vec<ReminderChange>, Option<String>), ReminderError> {
    let mut staged = projection.clone();
    let mut changes = Vec::new();
    let mut diagnostic = None;
    for request in requests {
        if let ReminderRequest::Tool(command) = request {
            let reply = resolve_tool(
                &mut staged,
                character,
                command.clone(),
                now,
                zone,
                policy,
                &mut changes,
            );
            if !reply.ok {
                // A tool error is a canonical, visible result. It carries no
                // record mutation and does not invalidate the whole reply.
                return Ok((Vec::new(), Some(reply.text)));
            }
            diagnostic = Some(reply.text);
            continue;
        }
        apply_request(
            &mut staged,
            character,
            request,
            now,
            zone,
            policy,
            &mut changes,
        )?;
    }
    *projection = staged;
    Ok((changes, diagnostic))
}

fn apply_request(
    projection: &mut ReminderProjection,
    character: CharacterId,
    request: &ReminderRequest,
    now: UtcInstant,
    zone: &TimeZoneId,
    policy: LocalTimePolicy,
    changes: &mut Vec<ReminderChange>,
) -> Result<(), ReminderError> {
    match request {
        ReminderRequest::StructuredAdd { due_iso, text } => {
            let due = parse_structured_due(due_iso, zone)?;
            let record = projection.apply_create(
                character,
                ReminderKind::Reminder,
                text.clone(),
                due,
                RepeatRule::Once,
                policy,
                zone,
                now,
            )?;
            changes.push(ReminderChange::Scheduled(record));
        }
        ReminderRequest::StructuredTimer {
            delay_seconds,
            instruction,
        } => {
            let delay = duration_of(*delay_seconds)?;
            let record = projection.apply_create(
                character,
                ReminderKind::Timer,
                instruction.clone(),
                DueSpec::after(delay)?,
                RepeatRule::Once,
                policy,
                zone,
                now,
            )?;
            changes.push(ReminderChange::Scheduled(record));
        }
        ReminderRequest::StructuredDelete { number } => {
            let record = projection.apply_delete(character, *number)?;
            changes.push(ReminderChange::Deleted {
                id: record.id,
                number: record.number,
                character,
            });
        }
        ReminderRequest::Tool(_) => {
            return Err(ReminderError::Invalid(
                "tool requests are resolved by the batch resolver".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn resolve_tool(
    projection: &mut ReminderProjection,
    character: CharacterId,
    command: ReminderToolCommand,
    now: UtcInstant,
    zone: &TimeZoneId,
    policy: LocalTimePolicy,
    changes: &mut Vec<ReminderChange>,
) -> ReminderToolReply {
    let outcome = match command {
        ReminderToolCommand::List => return ReminderToolReply::ok(format_list(projection)),
        ReminderToolCommand::Add { text, due, repeat } => {
            parse_friendly_due(&due, now, zone, policy)
                .and_then(|due| {
                    projection.apply_create(
                        character,
                        ReminderKind::Reminder,
                        text,
                        due,
                        repeat.unwrap_or(RepeatRule::Once),
                        policy,
                        zone,
                        now,
                    )
                })
                .map(|record| {
                    let number = record.number;
                    changes.push(ReminderChange::Scheduled(record));
                    format!("Создано напоминание #{number}")
                })
        }
        ReminderToolCommand::Timer {
            instruction,
            delay_seconds,
        } => duration_of(delay_seconds)
            .and_then(|delay| {
                projection.apply_create(
                    character,
                    ReminderKind::Timer,
                    instruction,
                    DueSpec::after(delay)?,
                    RepeatRule::Once,
                    policy,
                    zone,
                    now,
                )
            })
            .map(|record| {
                let number = record.number;
                changes.push(ReminderChange::Scheduled(record));
                format!("Запущен таймер #{number}")
            }),
        ReminderToolCommand::Delete { number } => {
            projection.apply_delete(character, number).map(|record| {
                let number = record.number;
                changes.push(ReminderChange::Deleted {
                    id: record.id,
                    number,
                    character,
                });
                format!("Удалено напоминание #{number}")
            })
        }
        ReminderToolCommand::Update {
            number,
            text,
            due,
            repeat,
        } => {
            let due = match due {
                Some(due) => match parse_friendly_due(&due, now, zone, policy) {
                    Ok(due) => Some(due),
                    Err(error) => return ReminderToolReply::error(error.to_string()),
                },
                None => None,
            };
            let mut input = UpdateReminder::new(character, number);
            if let Some(text) = text {
                input = input.text(text);
            }
            if let Some(due) = due {
                input = input.due(due);
            }
            if let Some(repeat) = repeat {
                input = input.repeat(repeat);
            }
            projection.apply_update(input, zone, now).map(|record| {
                let number = record.number;
                changes.push(ReminderChange::Updated(record));
                format!("Обновлено напоминание #{number}")
            })
        }
    };
    match outcome {
        Ok(text) => ReminderToolReply::ok(text),
        Err(error) => ReminderToolReply::error(error.to_string()),
    }
}

fn format_list(projection: &ReminderProjection) -> String {
    let views = projection.reminder_views();
    if views.is_empty() {
        return "Нет активных напоминаний.".into();
    }
    let mut lines = vec![format!("Активные напоминания: {}", views.len())];
    for view in views {
        let state = match view.delivery.as_ref().map(|delivery| delivery.state) {
            Some(DeliveryState::Blocked) => " [доставка заблокирована, нужен повтор]",
            Some(DeliveryState::Retrying) => " [повтор доставки]",
            Some(DeliveryState::Cancelled) => " [доставка отменена]",
            Some(DeliveryState::Superseded) => " [доставка устарела]",
            _ => "",
        };
        lines.push(format!("{}{state}", view.summary()));
    }
    lines.join("\n")
}

fn duration_of(seconds: f64) -> Result<Duration, ReminderError> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err(ReminderError::Invalid(
            "delay must be a positive finite number".into(),
        ));
    }
    Duration::try_from_secs_f64(seconds)
        .map_err(|_| ReminderError::Invalid("delay is outside the supported range".into()))
}
