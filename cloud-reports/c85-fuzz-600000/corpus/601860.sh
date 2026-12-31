x=b
(
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      echo "iter:$?:$i"
      if (( $# == 0 )); then
        case "$x" in
          a*|b*)
            (( n+=1 ))
            printf '%s\0' "83:$x:$1:$#"
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
      if (( i > 1 )); then break; fi
    done
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
