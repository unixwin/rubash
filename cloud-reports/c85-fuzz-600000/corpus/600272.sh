x=ab
case "$x" in
  a*)
    if (( $# == 0 )); then
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            {
              read -r v
              printf '<%s>\n' "24:$x:$1:$#"
              [[ $x = a* ]]
            } >>out 2>&1 <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          return 3
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
