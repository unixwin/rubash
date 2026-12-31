x=ab
{
  read -r v
  case "$x" in
    a*|b*)
      for i in 1 2 3; do
        for j in a b; do
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (
                (
                  (( n+=1 ))
                  printf '<%s>\n' "15:$?:$x"
                  echo "err:$x" >&2
                  exit "$?"
                ) &
                wait "$!"
                echo "wait:$?"
              )
              return "$?"
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer bx
          if (( i == 2 )); then break 2; fi
          x+=a
        done
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
