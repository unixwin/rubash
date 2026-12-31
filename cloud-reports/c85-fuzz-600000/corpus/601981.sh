x=b
{
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  case "$x" in
    a*|b*)
      if [[ $x = a* ]]; then
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '%s\0' "16:$x" >&2
            [[ $x = a* ]]
            return 0
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer bx
      else
        echo "no:$x"
      fi
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  trap - DEBUG
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
