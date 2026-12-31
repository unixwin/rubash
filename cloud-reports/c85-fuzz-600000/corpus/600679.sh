x=a
v=$(
  trap 'echo "EXIT:$?:$x"' EXIT
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    for j in a b; do
      outer() {
        local x=$1
        inner() {
          local v=$x
          if [[ $x = a* ]]; then
            x+=z
            printf '<%s>\n' "5:$x:$1:$#"
            echo "err:$x" >&2
          else
            echo "no:$x"
          fi
          return 3
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer bx
      if (( i > 1 )); then continue 2; fi
      :
    done
  done
)
echo "sub:$?:$v"
echo "end:$?:$x"
