# The self-hosted hardware runner

The workflow `.github/workflows/hardware.yml` runs tests on real boards. The boards connect
to a machine of the maintainer. A self-hosted GitHub Actions runner on that machine runs
the job. This guide tells how to set up the machine and the runner.

The workflow is not a required status check and not part of `task ci`. If no runner with
the labels of a board is online, a dispatched run stays in the queue. GitHub cancels a
job after 24 hours in the queue. The schedule runs each profile. Thus a profile
without an online runner has a queued job each night.

## Board profiles

Each profile is a runner label and an option of the `board` input of the workflow.

| Profile | Board | Adapter | OpenOCD configuration | Tcl port |
|---|---|---|---|---|
| `samd21-cmsis-dap` | Arduino MKR WiFi 1010 (SAMD21) | CMSIS-DAP v1 | `-f interface/cmsis-dap.cfg -c "transport select swd" -f target/at91samdXX.cfg` | 16666 |
| `stm32f3-stlink` | STM32F3 Discovery | onboard ST-LINK/V2 (USB `0483:3748`) | `-f board/stm32f3discovery.cfg` | 16667 |
| `stm32f3-stlinkv3` | STM32F3 Discovery | external STLINK-V3 (USB `0483:374e`, `374f`, `3753` or `3754`) with SWO | `-f interface/stlink.cfg -c "hla_vid_pid <STLINK-V3 IDs>" -f target/stm32f3x.cfg` | 16668 |

The two STM32F3 profiles use the same board. The onboard ST-LINK/V2 has no SWO: the
solder bridge SB10 that connects PB3 to its SWO input is open (user manual UM1570). The
`stm32f3-stlinkv3` profile uses an STLINK-V3SET on the SWD header of the board instead:
from its connector CN6, SWO to PB3, NRST to NRST, SWDIO to PA13, SWCLK to PA14, GND to
GND and T_VCC to 3V. The CN4 jumpers of the Discovery stay closed. The onboard ST-LINK/V2
can stay on USB, but no OpenOCD may use it while the STLINK-V3 is in use: both drive the
same SWD lines. The profile accepts only the USB IDs of the STLINK-V3 family. Register a
runner for one of the two profiles of a board, not for both.

The `board` tests read the adapter from the environment variable `STM32F3_ADAPTER`
(`onboard` or `stlink-v3`, see `crates/openocd/tests/it/board.rs`). The job sets it from
the profile. With `stlink-v3`, the SWO test checks the lines of the firmware.

Do not add `adapter serial` to the SAMD21 profile. For this CMSIS-DAP v1 adapter,
OpenOCD 0.12.0 stops with "buffer overflow detected".

## What the job does

1. It checks out the commit and installs stable Rust with the target
   `thumbv7em-none-eabihf`.
2. It selects the profile of the board.
3. It runs the probe-rs tests of the board (`probe_rs::hardware_<board>_*`). These tests
   open the adapter themselves. Thus they run before OpenOCD starts.
4. For the STM32F3 Discovery, it builds the test firmware in `firmware/stm32f3-test/`.
5. It runs the tests of the board that start their own OpenOCD
   (`board::hardware_<board>_*`), one test at a time. They also run before the OpenOCD of
   the job starts, because the adapter takes one OpenOCD at a time.
6. It starts OpenOCD with the profile on the Tcl port of the profile. The job disables the
   GDB port and the Telnet port of OpenOCD. Then it waits for the Tcl port.
7. It runs `ocdctl status` against this OpenOCD.
8. It runs the other tests of the board that use OpenOCD (`hardware_<board>_*`).
9. It stops OpenOCD and waits until the process exits. This step always runs.
10. It uploads the OpenOCD log as the artifact `openocd-log-<profile>`.

The board name in the test names is `stm32f3discovery` or `mkrwifi1010`. The STM32F3
Discovery has the test `probe_rs::hardware_stm32f3discovery_reads_and_resets` and the
tests `board::hardware_stm32f3discovery_*`. The `board` tests write the test firmware to
flash when the board does not run it, and one of them always writes it. The SAMD21 board
has no test yet. If no test matches the filter, the step passes. Thus a green SAMD21 run
shows only two facts: OpenOCD opened its Tcl port with the profile, and `ocdctl status`
exited with code 0.

The other live tests expect the dummy adapter and no target. The job does not run them.
The `live tests (OpenOCD)` job of `ci.yml` runs them.

## What the runner machine needs

- Linux on x64 or arm64.
- OpenOCD 0.12.0 or later on `PATH`. The job does not install software, because the
  runner keeps its state between jobs.
- `rustup` for the runner user. The job installs the stable toolchain and the target
  `thumbv7em-none-eabihf` with it.
- A C compiler and `pkg-config`, for the build of the dependencies.
- Access to the USB adapters for the runner user. The OpenOCD package installs the udev
  rules `60-openocd.rules`. These rules give the group `plugdev` access to the adapters.
- One board and its adapter for each machine. The probe-rs backend opens the first
  adapter that it finds. A second adapter on the same machine can make the probe-rs test
  open the wrong adapter.

On Debian or Ubuntu, install the packages and add the runner user to `plugdev`:

```sh
sudo apt-get install openocd build-essential pkg-config
sudo useradd --create-home --groups plugdev github-runner
sudo udevadm control --reload-rules && sudo udevadm trigger
```

If your distribution does not install `60-openocd.rules`, copy the file from
`contrib/60-openocd.rules` of the OpenOCD source to `/etc/udev/rules.d/`.

Make sure that the runner user can open the adapter. As the runner user, start OpenOCD
with the profile of the board, and stop it with Ctrl+C.

## Register the runner

GitHub describes the steps in
[Adding self-hosted runners](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/add-runners).
In short:

1. Open the repository settings, then **Actions**, **Runners**, **New self-hosted runner**.
2. Select Linux and the architecture. GitHub shows the commands for the download and the
   registration token. The token expires after one hour. Do not store it.
3. As the runner user, download and extract the runner in its home directory.
4. Register the runner with the label `openocd-board` and the profile of the board.

For a machine with the STM32F3 Discovery, the registration command is this. Replace each
value in angle brackets:

```sh
./config.sh --url https://github.com/sunsided/openocd-rs --token <REGISTRATION_TOKEN> \
    --name <MACHINE_NAME> --labels openocd-board,stm32f3-stlink
```

The runner adds the labels `self-hosted`, `linux` and the architecture itself. For more
about labels, see
[Using labels with self-hosted runners](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/apply-labels).

Register one runner instance for each machine. One instance runs one job at a time. The
workflow keeps two runs of the same board apart, but not two runner instances on one
machine. Thus do not register a second instance on a machine with a board.

## Run the runner as a service

GitHub describes the service in
[Configuring the self-hosted runner application as a service](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/configure-the-application).
In the runner directory, install the service for the runner user and start it:

```sh
sudo ./svc.sh install github-runner
sudo ./svc.sh start
sudo ./svc.sh status
```

The service starts again after a reboot. If you change the group of the runner user, do
`sudo ./svc.sh stop` and `sudo ./svc.sh start`.

## Security

The repository is public. GitHub says that self-hosted runners "should almost never be used
for public repositories", because each fork can open a pull request with its own code. See
[Hardening for self-hosted runners](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners).
Thus obey these rules:

- The workflow has only the triggers `workflow_dispatch` and `schedule`. Do not add
  `pull_request`, `pull_request_target` or another trigger that runs code from a fork.
- Only users with write access can dispatch the workflow. Before a dispatch, read the
  changes on the branch that you select.
- Use a dedicated user for the runner. Do not give it `sudo`. Give it only the group
  `plugdev`.
- Keep no secrets, keys or tokens on the machine. The workflow uses no repository secrets.
- The job token can only read the repository contents. `actions/checkout` does not store
  the token.
- Use a machine that has no access to other systems, if possible.

The zizmor audit `self-hosted-runner` (persona `auditor`) flags the job. The workflow
ignores this finding with a comment, because the triggers run no code from forks.

## Enable the nightly run

The workflow has a schedule at 02:17 UTC. The job does not start until the repository
variable `HARDWARE_RUNNER_ENABLED` is `true`. Before that, a scheduled run skips the job.

1. Make sure that the runner is online and that a dispatched run passes.
2. Open the repository settings, then **Secrets and variables**, **Actions**, **Variables**.
3. Add the repository variable `HARDWARE_RUNNER_ENABLED` with the value `true`.

To stop the nightly run, delete the variable or set it to `false`. For more about
variables, see
[Store information in variables](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-variables).

## Run the job by hand

Open **Actions**, then **Hardware**, then **Run workflow**. Select the branch and the board.
With the GitHub CLI:

```sh
gh workflow run hardware.yml --ref main -f board=stm32f3-stlink
```

## Add a board profile

1. Select a profile name: the board, then the adapter, for example `rp2040-picoprobe`.
2. In `hardware.yml`, add the name to the `options` of the `board` input and to the
   board list of the schedule in the `matrix`.
3. In the step "Select the board profile", add a `case` branch. Set a Tcl port that no
   other profile uses, the board name of the tests and the OpenOCD arguments.
4. Add the name to the labels in `.github/actionlint.yaml`.
5. Add the label to the runner. You can add a label in the runner settings on GitHub.
6. Name the tests of the board `hardware_<board>_<what>`. Mark each test with
   `#[ignore]`. Put tests that open the adapter themselves in the `probe_rs` module, and
   tests that start their own OpenOCD in the `board` module.
7. Add a row to the table in this guide.
