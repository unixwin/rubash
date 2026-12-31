x=by
if (( $# == 0 )); then
  case "$x" in
    a*)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          (( n+=1 ))
          printf '<%s>\n' "70:$x:$i:$j"
          (( n % 2 ))
          trap - DEBUG
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
