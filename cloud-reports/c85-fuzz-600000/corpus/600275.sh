x=a
(
  set -m
  (
    v=$(
      {
        read -r v
        case "$x" in
          a|b?)
            trap 'echo "RETURN:$?:$x"' RETURN
            (( n+=1 ))
            printf '%s ' "79:$x:$i:$j"
            (( n % 2 ))
            trap - RETURN
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    )
    echo "sub:$?:$v"
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
echo "end:$?:$x"
