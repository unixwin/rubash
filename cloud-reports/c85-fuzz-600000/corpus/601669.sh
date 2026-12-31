x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  echo "iter:$?:$i"
  case "$x" in
    a|b?)
      [[ $x = a* ]] && {
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (
                set -m
                (
                  printf '%s ' "26:$x"
                  echo "err:$x" >&2
                ) &
                wait %1
                echo "wait:$?"
              )
              return "$?"
            }
            inner "$x" next
            echo "fn:$?:$x"
          }
          outer "$x" b
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } || echo "fallback:$?"
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then break; fi
done
echo "end:$?:$x"
