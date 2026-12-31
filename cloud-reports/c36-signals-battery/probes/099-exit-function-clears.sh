trap 'echo old' EXIT
forget() { trap - 0; return 13; }
forget
