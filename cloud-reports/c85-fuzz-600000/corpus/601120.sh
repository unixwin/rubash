x=a
{
  read -r v
  if [[ $x = a* ]]; then
    case "$x$i" in
      [ab]*)
        v=$(
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( n+=1 ))
              printf '%s ' "61:$x:$v" >&2
              false
            }
            ! inner "$x" next
            echo "fn:$?:$x"
          }
          outer ab "$x"
        )
        echo "sub:$?:$v"
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  else
    echo "no:$x"
  fi
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
