# account-onboarding Specification

## Purpose

帮助用户发现本机 Codex 和添加 DeepSeek 账号，分别核实登录、授权和可用读数。区分仅保存本地记录、单次查询和启用自动监控三种操作。

## Requirements

### Requirement: Local Codex discovery

AgentMochi SHALL offer local Codex executable suggestions without reading credentials, launching candidates or granting monitoring access.

#### Scenario: Desktop package outside PATH

- **WHEN** a local Codex installation can be located outside the process PATH
- **THEN** the connection page SHALL offer a valid local program for explicit confirmation and retain manual browsing

#### Scenario: Existing authorization

- **WHEN** discovery finds a new executable after a program update
- **THEN** the app SHALL NOT substitute it for the approved executable without explicit reauthorization

### Requirement: Account-specific activation

The settings window SHALL select the specific new Codex or DeepSeek account after saving and distinguish a one-off test from recurring access.

#### Scenario: Account created while detecting

- **WHEN** discovery finishes after a new account is saved
- **THEN** the connection view SHALL retain the new account selection and require confirmation before querying

#### Scenario: No valid reading

- **WHEN** an account lacks valid credentials, a supported sign-in, an active connection, or usable quota data
- **THEN** the UI SHALL indicate the problem without logging secrets or treating the missing reading as zero

### Requirement: Valid provider readings

AgentMochi SHALL retain service-specific semantics for Codex windows and DeepSeek balances.

#### Scenario: Multiple currencies and gifts

- **WHEN** a DeepSeek account reports two currencies with different balances
- **THEN** the app SHALL preserve currency units, avoid double counting gifts or deposits and avoid an account-level exhaustion warning based on a single empty currency if usable funds remain

#### Scenario: Confirmed runtime

- **WHEN** a Codex login is verified and a new reading is available
- **THEN** the monitor SHALL keep quota windows separate from credits, recheck account ownership and discard mismatched readings
