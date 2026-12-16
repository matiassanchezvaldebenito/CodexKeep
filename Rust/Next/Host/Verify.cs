using System.Runtime.InteropServices;
namespace CodexMatrix;
internal sealed partial class Program {
 [DllImport("matrix_native")] static extern int inspect_matrix(int i,int field);
 [DllImport("user32")] static extern nint GetDlgItem(nint h,int id);
 [DllImport("user32",CharSet=CharSet.Unicode)] static extern nint SendMessageW(nint h,int m,nint a,nint b);
 [DllImport("user32",CharSet=CharSet.Unicode)] static extern nint SendMessageW(nint h,int m,nint a,string b);
 async Task VerifyNative(string path){
 using var log=new StreamWriter(path){AutoFlush=true};
 void Check(bool ok,string test){log.WriteLine((ok?"PASS ":"FAIL ")+test);if(!ok)throw new InvalidOperationException(test);}
 void Click(int x,int y){var xy=(nint)((y<<16)|x);SendMessageW(hwnd,0x201,1,xy);SendMessageW(hwnd,0x202,0,xy);Publish();}
 int X(int i)=>inspect_matrix(i,0);
 int Y(int i)=>inspect_matrix(i,1);
 int R(int i)=>inspect_matrix(i,2);
 int scale=inspect_matrix(0,6); int P(int x)=>x*scale/96;
 var original=vm.Cards.ToArray();
 Check(original.Length==6 && original.All(c=>c.Messages.Count==8) && Enumerable.Range(0,6).All(i=>R(i)>X(i)),"six native panes");
 foreach(int n in new[]{1,2,4,6}){
   for(int i=0;i<n;i++)original[i].Streaming="delta "+i;
   Publish();
   Check(Enumerable.Range(0,6).All(i=>inspect_matrix(i,7)==(i<n?9:8)),"native streaming panes "+n);
   for(int i=0;i<n;i++)original[i].Streaming="";
   Publish();
 }
 string Draft(int i)=>"prueba ñ 🚗 "+i+"\r\n\t\\fin";
 for(int i=0;i<6;i++)SendMessageW(GetDlgItem(hwnd,100+i),0xc2,1,Draft(i));
 Publish();
 Check(original.Select((c,i)=>c.Draft==Draft(i)).All(v=>v),"six independent drafts with unicode + newline");
 Click(R(0)-P(44),Y(0)+P(13));
 Check(R(1)==0&&R(0)>0,"zoom");
 var localId=original[0].Id;
 original[0].Id="assigned";
 Publish();
 Check(R(1)==0 && R(0)>0 && original[0].Draft==Draft(0),"first send preserves zoom and editor on thread assignment");
 original[0].Id=localId;
 Click(R(0)-P(44),Y(0)+P(13));
 Check(R(1)>0,"restore grid");
 var src=((Y(0)+P(10))<<16)|(X(0)+P(20));
 var dst=((Y(3)+P(10))<<16)|(X(3)+P(20));
 SendMessageW(hwnd,0x201,1,src);SendMessageW(hwnd,0x202,0,dst);Publish();
 Check(vm.Cards[3]==original[0]&&vm.Cards[3].Draft==Draft(0),"drag preserves draft");
 Click(R(3)-P(16),Y(3)+P(12));
 Check(vm.Cards.Count==5&&!vm.Cards.Contains(original[0]),"discard");
 Click(P(282),P(21));
 Check(vm.Cards.Count==6&&vm.Cards[3]==original[0],"undo");
 for(int n=6;n>=1;n--){
 Check(vm.Cards.Count==n&&Enumerable.Range(0,n).All(i=>R(i)>X(i)),"layout "+n);
 Click(R(0)-P(16),Y(0)+P(12));
 }
 for(int i=0;i<6;i++)Click(P(282),P(21));
 Check(original.Select((c,i)=>vm.Cards.Contains(c)&&c.Draft==Draft(i)).All(x=>x),"undo all and preserve drafts");
 var card=vm.Cards[0];Fill(card,24);Publish();
 int Offset()=>inspect_matrix(0,4);
 int Max()=>inspect_matrix(0,5);
 Check(Offset()==Max()&&Max()>=3000,"full history at end");
 scroll_matrix(-3000);int position=Offset();
 Check(position==Max()-3000,"scroll 3000");
 card.Messages.Add(new ChatMessage("last","assistant","Final"));Publish();
 Check(position==Offset(),"append preserves reading position");
 int before=Max();card.Messages.Insert(0,new ChatMessage("older","assistant","Anterior"));Publish();
 Check(Offset()==position+Max()-before&&Max()>before,"prepend anchor");
 scroll_matrix(100000);
 Check(Offset()==Max(),"return to latest");
 int prior=inspect_matrix(0,7), users=inspect_matrix(0,8);
 card.Busy=true;card.PendingId="local";card.PendingText="En curso";card.Streaming="parcial";Publish();
 Check(inspect_matrix(0,7)==prior+2 && inspect_matrix(0,8)==users+1,"outgoing and partial reply shown together");
 card.Streaming="parcial 2";Publish();
 Check(inspect_matrix(0,7)==prior+2 && card.Messages.Count==prior,"delta replaces partial without changing saved history");
 card.Streaming="";card.PendingText="";card.PendingFiles=[typeof(Program).Assembly.Location];Publish();
 Check(inspect_matrix(0,8)==users+1,"attachment-only pending turn visible");
 card.PendingFiles=[];card.PendingId=null;card.PendingText=null;Publish();
 Check(inspect_matrix(0,7)==prior,"no ghost pending turn");
 vm.QueueNext(card);Publish();
 Check(card.HasNext&&card.Draft.Length==0,"queue");
 Receive("cancelNext",0,"");
 Check(SendMessageW(GetDlgItem(hwnd,100),14,0,0)==card.Draft.Length,"queued draft visible before next key");
 Check(!card.HasNext&&card.Draft.Length>0,"recover queued draft");
 card.PendingId="one";card.PendingText="first";
 card.LastResult=new SendResult("queue","turn-1","answer");
 card.PendingText=null;card.PendingId=null;
 card.LastResult=null;card.PendingId="two";card.PendingText="second";Publish();
 Check(inspect_matrix(0,7)==prior+3 && inspect_matrix(0,8)==users+2,"completed turn survives queue handoff");
 card.PendingText=null;card.PendingId=null;card.Busy=false;
 card.Messages.Add(new ChatMessage("first","user","first"));
 card.Messages.Add(new ChatMessage("answer","assistant","answer"));Publish();
 Check(inspect_matrix(0,7)==prior+2 && inspect_matrix(0,8)==users+1,"canonical history replaces preview exactly once");
 Receive("drop",0,typeof(Program).Assembly.Location);Publish();
 Check(card.Files.Count==1,"attach by path");
 card.Files[0]=typeof(MatrixVm).Assembly.Location;
 Receive("removeFile",0,"0");
 Check(card.Files.Count==1 && card.Files[0]==typeof(MatrixVm).Assembly.Location,"stale file index rejected");
 Receive("removeFile",0,"0");Publish();
 Check(card.Files.Count==0,"remove attachment");
 Receive("desktop",0,"");Publish();Check(!card.DesktopOnly,"toggle terminal mode");
 // Exercise the same 1.2 engine with unsent new conversations only.
 var sandbox=Path.Combine(Path.GetDirectoryName(Diagnostics.DirectoryPath)!, "VerifyData");
 var store=new WorkspaceStore(sandbox);
 var checkout=Path.GetFullPath("../../../../../../CodexMatrix-1.2",AppContext.BaseDirectory);
 using var git=System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo("git.exe","symbolic-ref --short -q HEAD"){
    WorkingDirectory=checkout, CreateNoWindow=true, UseShellExecute=false, RedirectStandardOutput=true,
    StandardOutputEncoding=System.Text.Encoding.UTF8
 })!;
 string branch=(await git.StandardOutput.ReadToEndAsync()).Trim();
 await git.WaitForExitAsync();
 Check(git.ExitCode is 0 or 1,"git checkout");
 if(git.ExitCode==1) branch="Sin rama · ";
 using(var first=new MatrixVm(store)){
    await first.CreateAsync(checkout);
    await first.CreateAsync(checkout);
    var fresh=first.Cards[0];
    Check(fresh.IsNew&&fresh.GitLabel.Contains(" / "+branch),"real Git branch");
    Check(first.Cards.All(c=>c.Conflict),"shared checkout warning");
    fresh.Note="Nota privada de control";fresh.Title="Nombre local";fresh.Draft=Draft(5);
    first.Discard(first.Cards[1]);first.Flush();
    Check(first.ServerPid==null,"no Codex process for new draft");
 }
 using(var next=new MatrixVm(store)){
    var active=next.Cards.Single();
    Check(active.Note=="Nota privada de control"&&active.Title=="Nombre local"&&active.Draft==Draft(5),"saved note, title and multiline draft");
    next.Undo();
    Check(next.Cards.Count==2&&next.Cards.All(c=>c.IsNew),"undo after restart");
    Check(next.ServerPid==null,"no real messages");
 }
 var edit=GetDlgItem(hwnd,100);
 foreach(var c in vm.Cards)c.Draft="";
 Publish();
 SendMessageW(edit,0xc2,1,"privado");
 SendMessageW(edit,0xb1,0,-1);
 SendMessageW(edit,0xc2,1,"");
 Check(SendMessageW(edit,0xc6,0,0)!=0 && card.Draft=="","undo contains deleted draft");
 Receive("move",0,"1");
 SendMessageW(edit,0x304,0,0);
 Check(vm.Cards[0]!=card && vm.Cards.All(c=>c.Draft=="") && SendMessageW(edit,14,0,0)==0,"undo never crosses chats");
 log.WriteLine("FIN");
 }
}
