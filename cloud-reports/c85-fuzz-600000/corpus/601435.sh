x=b
for ((i=1;i<=3;i++)); do
  if [[ $x = b* ]]; then continue; fi
  case "$x$1" in
    a*|b*)
      outer() {
        local x=$1
        inner() {
          local v=$x
          if [[ $x = a* ]]; then
            trap 'echo "ERR:$?:$x" >&2' ERR
            v=$(
              printf '<%s>\n' "15:$x:$1:$#"
              [[ $x = a* ]]
            )
            echo "sub:$?:$v"
            trap - ERR
          else
            echo "no:$x"
          fi
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  x+=a
done
echo "end:$?:$x"
