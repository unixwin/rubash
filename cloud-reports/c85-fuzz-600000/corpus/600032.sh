x=ab
if [[ $x = a* ]]; then
  for i in 1 2 3; do
    if (( i == 2 )); then break; fi
    case "$x" in
      a|b?)
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s ' "73:$x:$i:$j"
              (exit 1)
              return "$?"
            }
            inner "$x" next
            echo "fn:$?:$x"
          }
          outer a b
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    :
  done
else
  echo "no:$x"
fi
