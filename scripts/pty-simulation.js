#!/usr/bin/env node
// Interactive PTY smoke-test simulator:
// - verifies real TTY detection
// - ANSI output cleanup
// - multi-step write_stdin / output cursor / wait flow
const readline = require("readline");

const rl = readline.createInterface({
  input: process.stdin,
  output: process.stdout,
  terminal: false,
});

process.stdout.write("\x1b[32mPTY simulation ready\x1b[0m\n");
process.stdout.write(`tty=${process.stdin.isTTY ? "yes" : "no"}\n`);

rl.question("Name: ", (name) => {
  process.stdout.write(`Hello, ${name.trim()}!\n`);
  rl.question("Continue? [y/N] ", (answer) => {
    const choice = answer.trim().toLowerCase();
    if (choice === "y") {
      process.stdout.write("Installing ");
      let done = 0;
      const timer = setInterval(() => {
        process.stdout.write("#");
        done += 1;
        if (done >= 5) {
          clearInterval(timer);
          process.stdout.write("\nDone!\n");
          rl.close();
          process.exit(0);
        }
      }, 100);
      return;
    }
    process.stdout.write("Cancelled\n");
    rl.close();
    process.exit(2);
  });
});
