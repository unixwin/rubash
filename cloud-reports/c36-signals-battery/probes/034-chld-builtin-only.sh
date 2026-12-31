trap 'echo unexpected' CHLD
false || :
printf '%s\n' stable
