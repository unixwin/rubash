x=a
case "$x$1" in
  a*)
    {
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        echo "iter:$?:$i"
        [[ -n $x ]] && {
          trap 'echo "EXIT:$?:$x"' EXIT
          v=$(
            (( n+=1 ))
            printf '%s\n' "92:$x:$i:$j"
            (exit 4)
          )
          echo "sub:$?:$v"
        } || echo "fallback:$?"
        if (( i > 1 )); then continue; fi
      done
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
