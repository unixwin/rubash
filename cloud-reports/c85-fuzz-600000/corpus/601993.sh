x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  if [[ $x = b* ]]; then break; fi
  case "$x" in
    a*)
      (
        set -m
        (
          v=$(
            if (( $# == 0 )); then
              printf '<%s>\n' "92:$x:$1:$#"
              :
            else
              echo "no:$x"
            fi
          )
          echo "sub:$?:$v"
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  x+=a
done
