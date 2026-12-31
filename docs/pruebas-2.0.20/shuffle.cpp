#include <numeric>
#include <cstdio>
#include <vector>
#include <random>
#include <algorithm>
#include <cstring>
#include <cassert>
#include <sys/mman.h>
#include <fcntl.h>
int main(){
auto p=(char*)mmap(0,4999999875,PROT_READ,MAP_PRIVATE,open("../../datos-prueba/Pedidos-5GB.csv",O_RDONLY),0);
auto end=p+4999999875,head=strchr(p,'\n')+1;
std::vector<const char*> v;v.reserve(34379766);
for(auto s=head;s<end;){v.push_back(s);auto e=(char*)memchr(s,'\n',end-s);assert(e);while(e+1<end&&memcmp(e+1,"PED-",4)!=0){e=(char*)memchr(e+1,'\n',end-e-1);assert(e);}s=e+1;}
assert(v.size()==34379765);v.push_back(end);
std::vector<unsigned> a(34379765);std::iota(a.begin(),a.end(),0);std::mt19937 gen(20261229);std::shuffle(a.begin(),a.end(),gen);
auto f=fopen("shuffle.csv","wx");assert(f);setvbuf(f,NULL,_IOFBF,4194304);fwrite(p,1,head-p,f);
auto log=fopen("edits.txt","w");int fixed=0,n=0;
for(unsigned j=0;j<a.size();j++){auto i=a[j];fixed+=i==j;auto s=v[i],e=v[i+1];if(j%3438==0&&n<10000){auto t=s;for(int k=0;k<3;k++)t=strchr(t,';')+1;auto z=strchr(t,';');assert(z<e);fwrite(s,1,t-s,f);fputs("Revisado_TEST",f);s=z;fprintf(log,"%u %u\n",i+1,j+1);n++;}fwrite(s,1,e-s,f);}
assert(!ferror(f)&&!fclose(f));printf("fixed %d changed %d\n",fixed,n);}
