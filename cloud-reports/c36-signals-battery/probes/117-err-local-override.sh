trap 'echo top' ERR
f() { trap 'echo inner' ERR; false; :; }
f
false
