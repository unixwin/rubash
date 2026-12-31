x=ax
{
  read -r v
  case "$x" in
    a*)
      v=$(
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            if [[ $x = b* ]]; then break 2; fi
            (( n+=1 ))
            printf '<%s>\n' "68:$x:$v"
            :
            x+=a
          done
        done
      )
      echo "sub:$?:$v"
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
