shopt -s extglob
for v in bee ba bat beebats b bab
do
    case $v in
        +(b@(ee|a?(t))|s)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
