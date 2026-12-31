f() { trap 'echo new' DEBUG; echo body; }
trap 'echo old' DEBUG
f
echo top
