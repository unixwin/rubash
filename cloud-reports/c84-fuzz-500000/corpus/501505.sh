x='abBA'
a=(A 'b c' a)
shopt -s nocaseglob
r=x
cat <(printf '%s\n' "$(printf '[%s]' pre"${x^^[ab]}"_ d/[ab]?.?xt ${a[@]})" d/${u:-a' '*} ${!r})
