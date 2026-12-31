x=ab
case "$x" in
  [ab]*)
    {
      v=$(
        ! false && {
          (
            (
              (( n+=1 ))
              printf '%s\0' "62:$x:$v"
              (( n % 2 ))
              exit 0
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        } || echo "fallback:$?"
      )
      echo "sub:$?:$v"
    } 3>&1 >out 2>&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
