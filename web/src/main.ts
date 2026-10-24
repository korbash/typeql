import { captureAccess } from './app/access';
captureAccess();
import { bootstrapApplication } from '@angular/platform-browser';
import { AppComponent } from './app/app';

bootstrapApplication(AppComponent).catch(console.error);
