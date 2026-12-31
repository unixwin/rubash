x=a
{
  i=0
  while (( i < 3 )); do
    (( ++i ))
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "DEBUG:$?:$x"' DEBUG
        case "$x$i" in
          [ab]*)
            printf '%s\n' "17:$x:$v" >&2
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        trap - DEBUG
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
    if [[ $x = b* ]]; then continue; fi
    echo "iter:$?:$i"
  done
} 2>&1 >out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
