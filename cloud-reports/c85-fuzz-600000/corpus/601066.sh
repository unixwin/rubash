x=ax
trap 'echo "ERR:$?:$x"' ERR
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        case "$x" in
          [ab]*)
            (( n+=1 ))
            printf '%s\n' "99:$x" >&2
            (( n % 2 ))
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return 3
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ) &
  wait -f "$!"
  echo "wait:$?"
)
trap - ERR
echo "end:$?:$x"
