x=a
i=0
while (( i < 2 )); do
  (( ++i ))
  echo "iter:$?:$i"
  if ! false; then
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x" in
          a*|b*)
            (
              (
                x+=z
                printf '%s\0' "66:$x:$1:$#"
                false
                exit 3
              ) &
              wait -f "$!"
              echo "wait:$?"
            )
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return 3
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  else
    echo "no:$x"
  fi
  if (( i == 2 )); then continue; fi
done
