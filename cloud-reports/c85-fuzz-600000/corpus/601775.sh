x=ab
case "$x" in
  a*)
    v=$(
      i=0
      while (( i < 3 )); do
        (( ++i ))
        if (( i == 2 )); then continue; fi
        {
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          [[ -n $x ]] && {
            (( n+=1 ))
            printf '%s ' "1:$x:$1:$#"
            false
          } || echo "fallback:$?"
          trap - RETURN
        } 2>&1 >out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        echo "iter:$?:$i"
      done
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
