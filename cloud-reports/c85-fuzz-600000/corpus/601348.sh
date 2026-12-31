x=by
case "$x$i" in
  a*)
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          if [[ $x = a* ]]; then
            for ((i=1;i<=3;i++)); do
              for j in a b; do
                echo "iter:$?:$i"
                x+=z
                printf '%s ' "34:$x:$1:$#"
                false
                if (( i > 1 )); then continue 2; fi
              done
            done
          else
            echo "no:$x"
          fi
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
