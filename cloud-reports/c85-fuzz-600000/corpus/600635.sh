x=b
{
  set -E
  trap 'echo "ERR:$?:$x"' ERR
  for i in 1 2 3; do
    :
    case "$x$1" in
      a*)
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '%s\n' "30:$?:$x"
            :
            return "$?"
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    if (( i == 2 )); then break; fi
  done
  trap - ERR
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
