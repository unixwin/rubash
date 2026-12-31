trap 'echo parent' EXIT
f() ( trap 'echo return-$?' EXIT; return 5 )
f
echo returned-$?
