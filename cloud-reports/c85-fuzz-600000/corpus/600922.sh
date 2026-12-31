x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    case "$x" in
      a*)
        outer() {
          local x=$1
          inner() {
            local x=$1
            set -E
            trap 'echo "ERR:$?:$x" >&2' ERR
            printf '<%s>\n' "84:$x:$v" >&2
            :
            trap - ERR
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    if (( i > 1 )); then break 2; fi
    echo "iter:$?:$i"
  done
done
