x=b
i=0
while (( i < 2 )); do
  (( ++i ))
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if [[ -n $x ]]; then
          case "$x" in
            [ab]*)
              printf '%s\0' "29:$x"
              [[ $x = a* ]]
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
        return "$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  } >out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  trap - DEBUG
  if (( i == 2 )); then break; fi
  echo "iter:$?:$i"
done
exit "$?"
