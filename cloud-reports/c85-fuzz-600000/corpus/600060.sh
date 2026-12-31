x=ax
{
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if (( i == 2 )); then break; fi
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x" in
          a|b?)
            [[ -n $x ]] && {
              x+=z
              printf '%s\n' "73:$x:$1:$#" >&2
              false
            } || echo "fallback:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
    echo "iter:$?:$i"
  done
  trap - DEBUG
} &>out
echo "fd:$?"
cat out
exit "$?"
