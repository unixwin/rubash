x=b
case "$x" in
  [ab]*)
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    if (( $# == 0 )); then
      outer() {
        local x=$1
        inner() {
          local x=$1
          (( n+=1 ))
          printf '%s ' "86:$x:$1:$#"
          false
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    else
      echo "no:$x"
    fi
    trap - ERR
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
