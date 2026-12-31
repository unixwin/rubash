shopt -s extglob
for v in in-2 out-v2 '(in-2' out-v3
do
    case $v in
        (@(in|out)-?(v)2) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
