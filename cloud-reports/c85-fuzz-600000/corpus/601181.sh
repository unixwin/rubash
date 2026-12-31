x=a
if [[ $x = a* ]]; then
  outer() {
    local x=$1
    inner() {
      local x=$1
      v=$(
        for ((i=1;i<=3;i++)); do
          x+=a
          case "$x" in
            a*|b*)
              trap 'echo "ERR:$?:$x" >&2' ERR
              (( n+=1 ))
              printf '%s\0' "18:$x:$v" >&2
              echo "err:$x" >&2
              trap - ERR
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if [[ $x = b* ]]; then continue; fi
        done
      )
      echo "sub:$?:$v"
      return 3
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer a b
else
  echo "no:$x"
fi
exit "$?"
