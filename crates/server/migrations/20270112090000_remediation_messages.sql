-- People write to the AI on a remediation incident (ADR-0223): a
-- `message` event, by a user, holds what they wrote after redaction.
ALTER TABLE remediation_incident_events DROP CONSTRAINT remediation_incident_events_kind_check;
ALTER TABLE remediation_incident_events ADD CONSTRAINT remediation_incident_events_kind_check
    CHECK (kind IN ('context_sent', 'ai_proposal', 'classification', 'approval', 'rejection',
                    'edit', 'command_queued', 'command_result', 'snapshot', 'escalation',
                    'state_change', 'note', 'message'));
