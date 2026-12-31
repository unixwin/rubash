x=a
v=$(
  if [[ -n $x ]]; then
    trap 'echo "EXIT:$?:$x"' EXIT
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          [ab]*)
            for ((i=1;i<=3;i++)); do
              if [[ $x = b* ]]; then break; fi
              x+=z
              printf '%s\n' "74:$x:$i:$j" >&2
              (( n % 2 ))
              x+=a
            done
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        return 3
      }
      inner b
      echo "fn:$?:$x"
    }
    outer ab "$x"
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
echo "end:$?:$x"
