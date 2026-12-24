-- One more event: Wazuh does not answer, or most of its agents were lost
-- at once (ADR-0247).
ALTER TABLE notification_outbox DROP CONSTRAINT notification_outbox_event_check;
ALTER TABLE notification_outbox ADD CONSTRAINT notification_outbox_event_check
    CHECK (event IN ('incident.opened', 'incident.escalated', 'incident.resolved',
                     'approval.waiting', 'update.failed', 'backup.failed',
                     'update.available', 'ai_commands.changed', 'integration.disabled',
                     'network_scan.changed', 'wazuh.failing'));
