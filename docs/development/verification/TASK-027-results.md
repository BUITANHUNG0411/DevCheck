# TASK-027 clean install, upgrade and removal results

Host-run verifier: `tools/devdeck_verify/task-027-clean.py verify`. Evidence is from
disposable rootless Fedora 45 containers, one for the upgrade scenario and one for the
clean install. Containers were removed after each run. Synthetic seed data only.

## Outcome

- Overall: PASS
- A1: PASS
- A2: PASS
- A3: PASS
- A4: PASS
- A5: PASS
- A6: PASS

## RPM checksums (A5)

| Role | File | Version | SHA-256 |
| --- | --- | --- | --- |
| previous | DevDeck-0.0.9-1.fc45.x86_64.rpm | 0.0.9 | `c59c670184e0930a6e95c9f0bc1efff15ff3bf1363813c7b2d4fce687464b07d` |
| current | DevDeck-0.1.0-1.fc45.x86_64.rpm | 0.1.0 | `c7052d73cc558694ca512ac8c804a2a543817d8cff13c007336066c240f73977` |

## Steps

| Phase | Item | Status | Evidence |
| --- | --- | --- | --- |
| upgrade | A6 | PASS | rootless podman container with systemd PID 1 and a working user systemd manager (systemd-run --user) is available; A6 gate not triggered |
| upgrade | prev-install | PASS | installed previous RPM 0.0.9 (sha c59c670184e0) |
| upgrade | prev-launch | PASS | previous build launched and showed the Overview heading |
| upgrade | A2-seed | PASS | seeded project, run profile, terminal run+exit, focus session; projects=1 profiles=1 focus=1 |
| upgrade | prev-quit | PASS | previous build quit; no devdeck-desktop process |
| upgrade | A2-schema-before | PASS | previous schema max migration = 9 |
| upgrade | A2-upgrade | PASS | dnf upgrade to RPM 0.1.0 succeeded |
| upgrade | A1-upgrade-launch | PASS | upgraded build launched and showed the Overview heading |
| upgrade | A2 | PASS | seeded projects, profiles and focus history all present after upgrade; schema migrated 9 -> 10 (current max 10) |
| upgrade | A4-upgrade | PASS | after the upgraded 0.1.0 build launched and was used, a terminal running `sleep 600` in scope devdeck-a0f070c7-4958-432f-8fbd-e4e97d8709e6.scope was active before quit and is gone after quit; no devdeck-desktop process, devdeck-* scope or sleep 600 process remains |
| upgrade | A5 | PASS | installed /stage/current.rpm sha256 c7052d73cc558694ca512ac8c804a2a543817d8cff13c007336066c240f73977 equals the recorded build checksum |
| upgrade | A3 | PASS | dnf remove removed /usr/bin/devdeck-desktop; 11 user files hashed before and after removal are identical |
| clean | A1-install | PASS | clean install of RPM 0.1.0 succeeded |
| clean | A1 | PASS | clean install launched and showed the Overview heading; project_list=0 |
| clean | A4-clean | PASS | after clean launch, a terminal running `sleep 600` in scope devdeck-d38e6956-8316-4625-a16f-33271baf567b.scope was active before quit and is gone after quit; no devdeck-desktop process, devdeck-* scope or sleep 600 process remains |

Container exit codes: `{"upgrade": 0, "clean": 0}`

## Commands

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -B tools/devdeck_verify/task-027-clean.py build
PYTHONDONTWRITEBYTECODE=1 python3 -B tools/devdeck_verify/task-027-clean.py verify
PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest discover -s tools/devdeck_verify -p 'test_task_027.py'
```

