x=ax
{
  case "$x" in
    a*|b*)
      (
        set -m
        (
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              v=$(
                printf '%s ' "71:$?:$x"
                false
              )
              echo "sub:$?:$v"
              if [[ $x = b* ]]; then break 2; fi
              x+=a
            done
          done
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
