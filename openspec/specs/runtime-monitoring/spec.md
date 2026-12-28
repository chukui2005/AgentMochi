# runtime-monitoring Specification

## Purpose

在用户逐账号授权后通过本机已登录的程序刷新用量。核对登录身份、撤销和提醒状态，避免错误归属。不同服务的额度周期和刷新失败状态应能明确区分。

## Requirements

### Requirement: Explicit per-service authorization

The app SHALL require separate confirmation for recurring Codex and GitHub Copilot reads and bind at most one local account per service.

#### Scenario: Upgrade or one-off test

- **WHEN** the user upgrades, discovers a runtime, or requests a one-off test
- **THEN** the app SHALL NOT create a background grant

#### Scenario: Initial read succeeds

- **WHEN** the user confirms a trusted executable and current sign-in and a verified read succeeds
- **THEN** the app SHALL protect the path, executable digest and login fingerprint under the current Windows user, persist the sanitized reading, and schedule the next read even after restart

#### Scenario: A second alias uses the same service

- **WHEN** a service already has a background grant
- **THEN** the app SHALL prevent another alias from enrolling for that service until the current grant is revoked

### Requirement: Verified refresh and revocation

The app SHALL validate the approved file, account and authorization for each monitored read.

#### Scenario: Program or sign-in changes

- **WHEN** a binding is unreadable, a program changes, or login verification fails before or after a read
- **THEN** the app SHALL pause automatic reads, request reauthorization and never attribute the new quota to the old identity

#### Scenario: Revoke in flight

- **WHEN** the user revokes authorization while a read is pending
- **THEN** the app SHALL discard the response, remove the binding and stop scheduling that grant

#### Scenario: Throttled provider

- **WHEN** a provider returns a rate limit
- **THEN** scheduled reads, immediate refresh and reauthorization SHALL respect the remaining wait

### Requirement: Consistent quota and alerts

The app SHALL use the verified reading for status, the taskbar, dashboard, history and alert evaluation.

#### Scenario: Exhausted add-on credits

- **WHEN** the Codex account has remaining quota in its active windows and zero additional credits
- **THEN** window risk SHALL determine the ring and alerts while credits remain separately visible

#### Scenario: Codex crosses the warning threshold

- **WHEN** a fresh monitored Codex reading crosses a threshold after the baseline with sprites enabled and no suppression
- **THEN** the app SHALL use the installed ChatGPT sprite for the alert
