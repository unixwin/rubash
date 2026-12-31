trap 'echo final-$?' EXIT
trap 'exit 23' USR2
trap 'kill -USR2 $$; echo past' USR1
kill -USR1 $$
echo outside
