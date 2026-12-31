x=ab
case "$x" in
  a|b?)
    {
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      for ((i=1;i<=2;i++)); do
        x+=a
        (
          (
            (( n+=1 ))
            printf '%s\0' "71:$x:$v"
            :
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        if (( i > 1 )); then break; fi
      done
      trap - DEBUG
    } >>out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
