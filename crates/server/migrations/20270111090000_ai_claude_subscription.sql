-- AI through a Claude plan (ADR-0222): Claude Code on the central server,
-- signed in by an administrator, needs neither a key nor an address.
ALTER TABLE server_settings
    DROP CONSTRAINT server_settings_ai_provider_known,
    ADD CONSTRAINT server_settings_ai_provider_known
        CHECK (ai_provider IN ('anthropic', 'openai', 'openai_compatible', 'claude_subscription')),
    DROP CONSTRAINT server_settings_ai_needs_a_key,
    ADD CONSTRAINT server_settings_ai_needs_a_key
        CHECK (NOT ai_enabled OR ai_api_key IS NOT NULL
               OR ai_provider IN ('openai_compatible', 'claude_subscription'));
