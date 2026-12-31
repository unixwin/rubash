x=a
case "$x$1" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        set -o pipefail
        {
          if [[ $x = a* ]]; then
            x+=z
            printf '%s\0' "65:$x"
            [[ $x = a* ]]
          else
            echo "no:$x"
          fi
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return 0
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer a b
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
